//! The relay knows the ticket key. Only the box can approve a public key, issue a
//! challenge or bind a session to a registration. See notes/zero-trust.md.
use super::*;
use crate::{AppState, Who, sessions::SessionView};
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

const CHALLENGE_SECS: u64 = 90;
const ASK_SECS: u64 = 1800;
const MAX_PENDING: usize = 256;
pub(super) const PROOF: &str = "castle-proof";

fn digest(bytes: &[u8]) -> String { hex(&sha2::Sha256::digest(bytes)) }

pub(super) fn valid_key(key: &str) -> bool {
    key.len() == 130 && key.starts_with("04") && key.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

pub(crate) fn verify(public_key: &str, bytes: &[u8], signature: &str) -> bool {
    if !valid_key(public_key) || signature.len() != 128 { return false; }
    let (Some(key), Some(sig)) = (from_hex(public_key), from_hex(signature)) else { return false };
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key).verify(bytes, &sig).is_ok()
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Device {
    id: String,
    pub(super) person: String,
    key: String,
    device: String,
    place: String,
    at: u64,
}

impl Device {
    fn new(person: &str, key: String, device: String, place: String) -> Self {
        Self { id: random_hex(16), person: person.into(), key, device, place, at: now_secs() }
    }

    fn view(&self) -> Value {
        json!({"id":self.id,"person":self.person,"device":self.device,"place":self.place,"at":self.at,
            "code": &digest(self.key.as_bytes())[..10]})
    }
}

struct Challenge {
    device: Device,
    purpose: String,
    // Never recover a local identity from fields in the proof request.
    cloud: String,
    next: String,
    legacy: Option<String>,
}

pub(crate) struct Access {
    challenges: Mutex<HashMap<String, Challenge>>,
    waiting: Mutex<Vec<Device>>,
    journal: Mutex<Option<Connection>>,
}

fn unavailable() -> ApiError { ApiError(StatusCode::SERVICE_UNAVAILABLE, "Device records unavailable".into()) }
fn denied() -> ApiError { ApiError(StatusCode::FORBIDDEN, "This device needs approval".into()) }

impl Access {
    pub(super) fn open(meta: &Path) -> Self {
        let db = Connection::open(meta.join("edge.sqlite")).and_then(|db| {
            db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
                CREATE TABLE IF NOT EXISTS used (nonce TEXT PRIMARY KEY, expires INTEGER);
                CREATE INDEX IF NOT EXISTS expiry ON used(expires);
                CREATE TABLE IF NOT EXISTS recent (id INTEGER PRIMARY KEY, at INTEGER, person TEXT,
                    device TEXT, category TEXT, allowed INTEGER);")?;
            Ok(db)
        }).map_err(|e| eprintln!("[castled] door access log: {e}")).ok();
        Self { challenges: Mutex::default(), waiting: Mutex::default(), journal: Mutex::new(db) }
    }

    // The UNIQUE constraint covers concurrent replays and survives a daemon restart.
    fn once(&self, nonce: &str, at: u64) -> bool {
        let Ok(lock) = self.journal.lock() else { return false };
        let Some(db) = lock.as_ref() else { return false };
        let now = now_secs();
        now.abs_diff(at) <= CHALLENGE_SECS &&
            db.execute("DELETE FROM used WHERE expires < ?1", [now as i64]).is_ok() &&
            db.execute("INSERT INTO used VALUES (?1,?2)", params![nonce, (at + CHALLENGE_SECS) as i64]).is_ok()
    }

    fn recent(&self, who: &Who) -> ApiResult<Vec<Value>> {
        let lock = self.journal.lock().map_err(|_| unavailable())?;
        let db = lock.as_ref().ok_or_else(unavailable)?;
        let mut stmt = db.prepare("SELECT at,person,device,category,allowed FROM recent
            WHERE ?1 OR person=?2 ORDER BY id DESC LIMIT 100").map_err(|_| unavailable())?;
        let rows = stmt.query_map(params![who.admin, who.person], |row| Ok(json!({
            "at":row.get::<_,i64>(0)?, "person":row.get::<_,String>(1)?, "device":row.get::<_,String>(2)?,
            "category":row.get::<_,String>(3)?, "allowed":row.get::<_,bool>(4)?
        }))).map_err(|_| unavailable())?;
        rows.collect::<Result<Vec<_>,_>>().map_err(|_| unavailable())
    }

    fn record(&self, category: &str, actor: &(String,String), allowed: bool) -> rusqlite::Result<()> {
        let lock = self.journal.lock().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let db = lock.as_ref().ok_or(rusqlite::Error::InvalidQuery)?;
        db.execute("INSERT INTO recent(at,person,device,category,allowed) VALUES(?,?,?,?,?)",
            params![now_secs() as i64,actor.0,actor.1,category,allowed])?;
        db.execute("DELETE FROM recent WHERE id <= ?1", [db.last_insert_rowid()-2000])?;
        Ok(())
    }

    pub(super) fn joiner(&self, cloud: &str) -> Option<Value> {
        self.waiting.lock().ok()?.iter().find(|d| d.person == format!("join:{cloud}") && d.at+ASK_SECS >= now_secs()).map(Device::view)
    }

    pub(super) fn take(&self, id: &str, person: &str) -> ApiResult<Device> {
        let mut waiting = self.waiting.lock().map_err(|_| unavailable())?;
        let i = waiting.iter().position(|d| d.id == id && d.person == person && d.at+ASK_SECS >= now_secs()).ok_or_else(denied)?;
        Ok(waiting.remove(i))
    }
}

impl Door {
    fn registration(&self, person: &str, key: &str) -> Option<Device> {
        self.kept.lock().ok()?.devices.iter().find(|d| d.person == person && d.key == key).cloned()
    }

    pub(super) fn trust(&self, mut device: Device, local: &str) -> ApiResult<String> {
        let mut kept = self.kept.lock().map_err(|_| unavailable())?;
        if let Some(d) = kept.devices.iter().find(|d| d.person == local && d.key == device.key) {
            return Ok(d.id.clone());
        }
        device.person = local.into();
        let id = device.id.clone();
        kept.devices.push(device);
        if self.save(&kept).is_err() {
            kept.devices.pop();
            return Err(unavailable());
        }
        Ok(id)
    }

    pub(crate) fn session_key(&self, st: &AppState, session: &SessionView) -> Option<String> {
        let id = st.sessions.registration(&session.id)?;
        self.kept.lock().ok()?.devices.iter().find(|d| d.id == id && d.person == session.person).map(|d| d.key.clone())
    }
}

/// Only the loopback wizard supplies this key. Pairing poll data never supplies one.
pub(super) fn pair_here(st: &AppState, key: String) -> ApiResult<()> {
    if !valid_key(&key) { return Err(denied()); }
    let path = st.root.join(crate::META_DIR).join(MEMBERS_FILE);
    let mut kept: Kept = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unavailable())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
        Err(_) => return Err(unavailable()),
    };
    kept.devices.push(Device::new(people::OWNER, key, "Castle app".into(), "Castle computer".into()));
    Door::save_to(&path, &kept).map_err(|_| unavailable())
}

fn may_manage(st: &AppState, who: &Who, target: &str) -> bool {
    who.admin && (who.person == people::OWNER || st.people.get(target).is_some_and(|p| !p.is_admin()))
}

pub async fn list(State(st): State<Shared>, Extension(who): Extension<Who>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Value>> {
    let Some(door) = st.door.as_ref() else { return Ok(Json(json!({"on":false}))) };
    let sessions = st.sessions.list(None);
    let current = st.sessions.registration(caller.session());
    let devices = door.kept.lock().map_err(|_| unavailable())?.devices.clone();
    let devices: Vec<_> = devices.iter().filter(|d| d.person == who.person || may_manage(&st,&who,&d.person)).map(|d| {
        let mut value = d.view();
        value["current"] = json!(current.as_ref() == Some(&d.id));
        value["active"] = json!(sessions.iter().any(|s| s.door && st.sessions.registration(&s.id).as_ref() == Some(&d.id)));
        value
    }).collect();
    let waiting = door.devices.waiting.lock().map_err(|_| unavailable())?.clone();
    let pending: Vec<_> = waiting.iter().filter(|d| !d.person.starts_with("join:") && d.at+ASK_SECS >= now_secs() && may_manage(&st,&who,&d.person)).map(Device::view).collect();
    Ok(Json(json!({"on":true,"devices":devices,"pending":pending,"recent":door.devices.recent(&who)?})))
}

#[derive(Deserialize)]
pub struct Decision { id: String, person: String, action: String }

pub async fn decide(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<Decision>) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    if !may_manage(&st,&who,&b.person) && !(b.action == "revoke" && b.person == who.person) { return Err(denied()); }
    match b.action.as_str() {
        "allow" | "deny" => {
            let device = door.devices.take(&b.id, &b.person)?;
            if b.action == "allow" { door.trust(device, &b.person)?; }
        }
        "revoke" => {
            {
                let mut kept = door.kept.lock().map_err(|_| unavailable())?;
                let i = kept.devices.iter().position(|d| d.id == b.id && d.person == b.person).ok_or_else(denied)?;
                kept.devices.remove(i);
                door.save(&kept).map_err(|_| unavailable())?;
            }
            for s in st.sessions.list(None) {
                if s.door && st.sessions.registration(&s.id).as_ref() == Some(&b.id) {
                    st.sessions.end(&s.id).map_err(|_| unavailable())?;
                    st.end_links_of(&s.id);
                }
            }
            door.prune_approved(&st);
        }
        _ => return Err(ApiError::bad("Unknown device action")),
    }
    st.global.note("door.device-decided",&format!("{} · {} · {}",who.person,b.action,b.person));
    Ok(Json(json!({"ok":true})))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Enroll { pub public_key: String }

/// Private trust is determined by the actual caller, never a forwarded header
/// or Who.door (which describes the account's grants, even at home).
pub async fn enroll(State(st): State<Shared>, Extension(who): Extension<Who>, Extension(caller): Extension<Caller>, Json(b): Json<Enroll>) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    let session = st.sessions.get(caller.session());
    if session.as_ref().is_some_and(|s| s.door) || !valid_key(&b.public_key) { return Err(denied()); }
    let d = Device::new(&who.person, b.public_key, session.as_ref().map(|s| s.device.clone()).unwrap_or_else(|| "Castle app".into()), "Private connection".into());
    if who.person != people::OWNER {
        let s = session.filter(|_| !who.admin).ok_or_else(denied)?;
        st.sessions.migrate(&s.id, "").map_err(|_| denied())?;
    }
    door.trust(d,&who.person)?;
    Ok(Json(json!({"ok":true})))
}

#[derive(Clone,Default)]
pub(super) struct Actor(Arc<Mutex<(String,String)>>);
impl Actor {
    fn set(&self, person:&str, name:&str) {
        if let Ok(mut actor) = self.0.lock() {
            *actor = (person.into(), name.into());
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase",default)]
#[derive(Default)]
pub(super) struct Begin {
    public_key:String, t:String, mode:String, next:String, join:String, device:String,
}

pub(super) async fn challenge(State(st):State<Shared>, headers:HeaderMap, Extension(actor):Extension<Actor>, Extension(visitor):Extension<EdgeVisitor>, Json(b):Json<Begin>) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    if !valid_key(&b.public_key) { return Err(denied()); }
    let mut legacy = None;
    let (cloud, local, input) = match b.mode.as_str() {
        "browser" | "app" => {
            let kind = if b.mode == "browser" {TicketKind::Browser} else {TicketKind::App};
            let (cloud,_,local) = door.check_ticket(&b.t,kind).map_err(|_|denied())?;
            if st.people.get(&local).is_none() { return Err(denied()); }
            (cloud,local,b.t)
        }
        // A join proof can only queue a request for an unmapped account. It
        // cannot mint a session. /door/decide must name this exact pending id.
        "join" if !b.join.is_empty() && b.join.len()<=128 && door.member(&b.join).is_none() =>
            (b.join.clone(),format!("join:{}",b.join),b.join),
        "migrate" => {
            let (secret,_) = door_secret(&headers).ok_or_else(denied)?;
            let s = st.sessions.inspect_door(&secret).ok_or_else(denied)?;
            if st.sessions.registration(&s.id).is_some() || !st.people.get(&s.person).is_some_and(|p| !p.is_admin()) { return Err(denied()); }
            legacy = Some(s.id);
            (door.cloud_person(&s.person).ok_or_else(denied)?,s.person,String::new())
        }
        _ => return Err(denied()),
    };
    let name = if b.mode=="app" { clean_label(&b.device) } else { String::new() };
    let name = if name.is_empty() { browser_device(&headers) } else { name };
    actor.set(&local,&name);
    let device = Device::new(&local,b.public_key,name,at_place(&visitor.0,&visitor.1));
    let purpose = format!("{}\n{}",b.mode,digest(input.as_bytes()));
    let mut pending = door.devices.challenges.lock().map_err(|_| unavailable())?;
    pending.retain(|_,c| c.device.at+CHALLENGE_SECS >= now_secs());
    if pending.len()>=MAX_NONCES {return Err(unavailable());}
    let nonce = random_hex(32);
    pending.insert(nonce.clone(), Challenge {device, purpose, cloud, next:safe_next(&door.config.name,&b.next), legacy});
    Ok(Json(json!({"nonce":nonce})))
}

#[derive(Deserialize)]
pub(super) struct Proof { nonce:String, signature:String }

pub(super) async fn prove(State(st):State<Shared>, headers:HeaderMap, Extension(actor):Extension<Actor>, Extension(visitor):Extension<EdgeVisitor>, Json(b):Json<Proof>) -> ApiResult<Response> {
    let door = door_of(&st)?;
    let challenge = door.devices.challenges.lock().map_err(|_| unavailable())?.remove(&b.nonce).ok_or_else(denied)?;
    let d = challenge.device;
    let local = d.person.clone();
    actor.set(&local,&d.device);
    let signed = format!("castle-device-v1\n{}\n{}\n{}\n{}",door.config.name,challenge.purpose,d.key,b.nonce);
    if d.at+CHALLENGE_SECS < now_secs() || !verify(&d.key,signed.as_bytes(),&b.signature) {return Err(denied());}
    let join = challenge.purpose.starts_with("join\n");
    if !join && (door.member(&challenge.cloud).as_ref()!=Some(&local) || st.people.get(&local).is_none()) {return Err(denied());}
    if let Some(id) = challenge.legacy {
        let (secret,_) = door_secret(&headers).ok_or_else(denied)?;
        let s = st.sessions.inspect_door(&secret).filter(|s| s.id==id).ok_or_else(denied)?;
        if !st.people.get(&s.person).is_some_and(|p| !p.is_admin()) { return Err(denied()); }
        let device = door.registration(&local,&d.key).unwrap_or(d);
        st.sessions.migrate(&id,&device.id).map_err(|_| denied())?;
        let registration = door.trust(device,&local)?;
        if st.sessions.registration(&id).as_ref()!=Some(&registration) {return Err(denied());}
        st.global.note("door.device-migrated",&local);
        return Ok(Json(json!({"sessionId":id})).into_response());
    }
    let Some(approved) = door.registration(&local,&d.key).filter(|_| !join) else {
        let mut waiting = door.devices.waiting.lock().map_err(|_|unavailable())?;
        waiting.retain(|p| p.at+ASK_SECS>=now_secs());
        if !waiting.iter().any(|p| p.person==local && p.key==d.key) {
            if waiting.len()>=MAX_PENDING {return Err(unavailable());}
            waiting.push(d);
            drop(waiting);
            st.global.note("door.device-request",if join {"New member device"} else {&local});
        }
        return Ok((StatusCode::ACCEPTED,Json(json!({"pending":true}))).into_response());
    };
    let started = st.sessions.start_door(&d.device,&local,&d.place,&approved.id).map_err(|_|unavailable())?;
    let new = door.first_signin_from(&visitor.0);
    st.global.note("door.signin",&signin_line(&visitor.0,&visitor.1,new,&local,&d.device));
    let mut answer = json!({"sessionId":started.view.id,"castle":door.config.name});
    if challenge.purpose.starts_with("browser\n") {
        answer["next"]=json!(challenge.next);
        let cookie = format!("{COOKIE}={}; Path=/{}/; Max-Age={}; HttpOnly; Secure; SameSite=Lax",started.secret,door.config.name,crate::sessions::DOOR_LONGEST.as_secs());
        Ok(([(header::SET_COOKIE,cookie)],Json(answer)).into_response())
    } else {
        answer["session"]=json!(started.secret);
        answer["person"]=json!({"id":local,"name":st.people.get(&local).map(|p|p.name).unwrap_or_default()});
        answer["grants"]=json!(grants_of(&st,&local));
        Ok(Json(answer).into_response())
    }
}

/// Verify a digest before accepting the body. The body digest is part of the
/// signature, so an untrusted relay cannot rewrite an approval or an upload.
pub(super) async fn authenticated(st:&AppState, door:&Door, req:Request) -> Result<Request,Response> {
    let reject = || refuse(StatusCode::UNAUTHORIZED,crate::SIGNED_OUT);
    let (secret,_) = door_secret(req.headers()).ok_or_else(reject)?;
    let session = st.sessions.inspect_door(&secret).ok_or_else(reject)?;
    let key = door.session_key(st,&session).ok_or_else(reject)?;
    let header = req.headers().get(PROOF).and_then(|h|h.to_str().ok()).ok_or_else(reject)?;
    let fields:Vec<_> = header.split('.').collect();
    let [at,nonce,hash,sig] = fields.as_slice() else { return Err(reject()) };
    if nonce.len()!=32 || from_hex(nonce).is_none() || hash.len()!=64 {return Err(reject());}
    let at = at.parse::<u64>().map_err(|_| reject())?;
    let uri = req.extensions().get::<axum::extract::OriginalUri>().map(|u| &u.0).unwrap_or(req.uri()).path_and_query().ok_or_else(reject)?;
    let master = req.headers().get(crate::master::HEADER).and_then(|v|v.to_str().ok()).unwrap_or("");
    let message = format!("castle-request-v1\n{}\n{at}\n{nonce}\n{}\n{uri}\n{master}\n{hash}",session.id,req.method());
    if !verify(&key,message.as_bytes(),sig) || !door.devices.once(nonce,at) {return Err(reject());}
    let hash = hash.to_string();
    let (mut parts,body) = req.into_parts();
    parts.headers.remove(PROOF);
    let limit = if parts.method==Method::PUT || is_app_path(&door.config.name,parts.uri.path()) { MAX_DOOR_UPLOAD as usize } else { crate::MAX_RECORDED_BODY.max(MAX_BODY) };
    let bytes = axum::body::to_bytes(body,limit).await.map_err(|_|refuse(StatusCode::PAYLOAD_TOO_LARGE,"Request too large"))?;
    if digest(&bytes)!=hash {return Err(reject());}
    Ok(Request::from_parts(parts,Body::from(bytes)))
}

fn category(path:&str) -> &'static str {
    let part = path.strip_prefix("api/v1/").unwrap_or(path).split('/').next().unwrap_or("");
    match part {
        "enter"|"prove"|"me"|"session"|"signout"|"handoff" => "Sign-in",
        "door"|"security"|"people"|"sessions" => "Security",
        "apps" => "Apps",
        "media"|"theater" => "Media",
        "list"|"file"|"thumb"|"download"|"upload"|"stat"|"folder" => "Files",
        "host"|"setup"|"system" => "Box",
        ""|"assets"|"hello" => "Page",
        _ => "Other",
    }
}

/// Outside guard so even malformed requests, invalid HMACs and 404s are seen.
/// No query, filename, ticket or arbitrary path is saved here.
pub(super) async fn audit(State(st):State<Shared>,mut req:Request,next:Next)->Response {
    let Some(door)=st.door.as_ref() else {return next.run(req).await};
    let path = req.uri().path().strip_prefix(&format!("/{}/",door.config.name)).unwrap_or("unknown");
    let kind = category(path);
    let actor = Actor::default();
    let link = if let Some(p)=path.strip_prefix("api/v1/media/") {
        st.theater.ticket_owner(p.split('/').next().unwrap_or(""))
    } else if let Some(t)=path.strip_prefix("api/v1/download/") {
        st.downloads.get(t).map(|d|d.owner)
    } else { None };
    let session = match &link {
        Some(id)=>st.sessions.get(id).filter(|s|s.door),
        None=>door_secret(req.headers()).and_then(|(s,_)|st.sessions.inspect_door(&s)),
    };
    if let Some(s)=&session {actor.set(&s.person,&s.device);}
    req.extensions_mut().insert(actor.clone());
    let res=if link.is_some() && session.as_ref().and_then(|s|door.session_key(&st,s)).is_none() {
        refuse(StatusCode::NOT_FOUND,"not found")
    } else { next.run(req).await };
    let allowed = (res.status().is_success() || res.status().is_redirection()) && !(kind=="Sign-in" && res.status()==StatusCode::ACCEPTED);
    let who = actor.0.lock().map(|v| v.clone()).unwrap_or_default();
    if let Err(e)=door.devices.record(kind,&who,allowed) { eprintln!("[castled] door log: {e}"); }
    res
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::{edge_req, test_box_with_door};
    use ring::{rand::SystemRandom,signature::{EcdsaKeyPair,KeyPair,ECDSA_P256_SHA256_FIXED_SIGNING}};
    use tower::ServiceExt;

    pub struct Client(EcdsaKeyPair);
    impl Client {
        pub fn new()->Self {
            let rng=SystemRandom::new();
            let alg=&ECDSA_P256_SHA256_FIXED_SIGNING;
            let pk=EcdsaKeyPair::generate_pkcs8(alg,&rng).unwrap();
            Self(EcdsaKeyPair::from_pkcs8(alg,pk.as_ref(),&rng).unwrap())
        }
        fn key(&self)->String {hex(self.0.public_key().as_ref())}
        fn sign(&self,s:&str)->String {hex(self.0.sign(&SystemRandom::new(),s.as_bytes()).unwrap().as_ref())}
        pub fn trust(&self,st:&Shared,person:&str)->String {
            st.door.as_ref().unwrap().trust(Device::new(person,self.key(),"Phone".into(),String::new()),person).unwrap()
        }
        pub fn proof(&self,id:&str,method:&str,path:&str,body:&str)->String {
            let nonce=random_hex(16);
            let at=now_secs();
            let hash=digest(body.as_bytes());
            let sig=self.sign(&format!("castle-request-v1\n{id}\n{at}\n{nonce}\n{method}\n{path}\n\n{hash}"));
            format!("{at}.{nonce}.{hash}.{sig}")
        }
        pub async fn begin(&self,st:&Shared,key:&[u8],mode:&str,input:&str,auth:&str)->Value {
            let field=if mode=="join" {"join"} else {"t"};
            let res=post(st,key,"enter", json!({"mode":mode,field:input,"publicKey":self.key(),"next":"/home/apps/money24/desk"}),auth).await;
            assert_eq!(res.status(),StatusCode::OK);
            let nonce=body(res).await["nonce"].as_str().unwrap().to_string();
            let sig=self.sign(&format!("castle-device-v1\nhome\n{mode}\n{}\n{}\n{nonce}",digest(input.as_bytes()),self.key()));
            json!({"nonce":nonce,"signature":sig})
        }
        pub async fn enter(&self,st:&Shared,key:&[u8],mode:&str,input:&str)->Response {
            let proof=self.begin(st,key,mode,input,"").await;
            post(st,key,"prove",proof,"").await
        }
    }
    pub async fn body(res:Response)->Value {
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(),1<<20).await.unwrap()).unwrap()
    }
    async fn post(st:&Shared,key:&[u8],path:&str,data:Value,auth:&str)->Response {
        let mut req=edge_req(key,"POST",&format!("/home/api/v1/{path}")).header(header::CONTENT_TYPE,"application/json");
        if !auth.is_empty(){req=req.header(header::AUTHORIZATION,format!("Bearer {auth}"));}
        router(st.clone()).oneshot(req.body(Body::from(data.to_string())).unwrap()).await.unwrap()
    }
    async fn private(st:&Shared, token:&str, body:Value)->Response {
        crate::router(st.clone(),None).oneshot(Request::builder().method("POST").uri("/api/v1/door/devices")
            .header(header::HOST,"127.0.0.1").header(header::AUTHORIZATION,format!("Bearer {token}"))
            .header(header::CONTENT_TYPE,"application/json").body(Body::from(body.to_string())).unwrap()).await.unwrap()
    }
    async fn access(st:&Shared,key:&[u8],token:&str,proof:&str)->Response {
        router(st.clone()).oneshot(edge_req(key,"GET","/home/api/v1/me").header(header::AUTHORIZATION,format!("Bearer {token}"))
            .header(PROOF,proof).body(Body::empty()).unwrap()).await.unwrap()
    }

    #[tokio::test]
    async fn relay_cannot_admit_a_device_or_reuse_its_proofs() {
        let root=std::env::temp_dir().join(format!("castle-device-{}",random_hex(8)));
        let (st,key)=test_box_with_door(&root,DEFAULT_CLOUD,None);
        let door=st.door.as_ref().unwrap();
        door.remember("cloud-owner",Some(people::OWNER)).unwrap();
        let client=Client::new();
        let ticket=|| mint_test_ticket(&key,"home","cloud-owner",&random_hex(16),now_secs()+60,true);
        assert_eq!(post(&st,&key,"enter",json!({"t":ticket()}),"").await.status(),403);
        let proof=client.begin(&st,&key,"app",&ticket(),"").await;
        let mut forged=proof.clone();
        forged["signature"]=json!(Client::new().sign("not this challenge"));
        assert_eq!(post(&st,&key,"prove",forged,"").await.status(),403);
        assert_eq!(post(&st,&key,"prove",proof,"").await.status(),403);
        let res=client.enter(&st,&key,"app",&ticket()).await;
        assert_eq!(res.status(),202);
        assert!(body(res).await.get("session").is_none());
        assert!(st.sessions.list(None).is_empty());
        let id=door.devices.waiting.lock().unwrap()[0].id.clone();
        let owner=st.sessions.start("Local",people::OWNER,None).unwrap();
        let action=|action:&str|json!({"action":action,"id":id,"person":"owner"});
        assert_eq!(private(&st,&owner.secret,action("allow")).await.status(),200);
        let proof=client.begin(&st,&key,"app",&ticket(),"").await;
        let res=post(&st,&key,"prove",proof.clone(),"").await;
        assert_eq!(res.status(),200);
        let result=body(res).await;
        assert_eq!(post(&st,&key,"prove",proof,"").await.status(),403);
        let token=result["session"].as_str().unwrap();
        let sid=result["sessionId"].as_str().unwrap();
        let sign=||client.proof(sid,"GET","/home/api/v1/me","");
        assert_eq!(access(&st,&key,token,"").await.status(),401);
        assert_eq!(access(&st,&key,token,&client.proof(sid,"GET","/home/api/v1/list","")).await.status(),401);
        let signed=sign();
        assert_eq!(access(&st,&key,token,&signed).await.status(),200);
        assert_eq!(access(&st,&key,token,&signed).await.status(),401);
        let approval=action("allow").to_string();
        let forged=action("revoke");
        let req=edge_req(&key,"POST","/home/api/v1/door/devices")
            .header(header::AUTHORIZATION,format!("Bearer {token}")).header(header::CONTENT_TYPE,"application/json")
            .header(PROOF,client.proof(sid,"POST","/home/api/v1/door/devices",&approval));
        assert_eq!(router(st.clone()).oneshot(req.body(Body::from(forged.to_string())).unwrap()).await.unwrap().status(),401);
        assert_eq!(private(&st,&owner.secret,action("revoke")).await.status(),200);
        assert!(!st.sessions.alive_id(sid));
        assert_eq!(access(&st,&key,token,&sign()).await.status(),401);
        assert_eq!(client.enter(&st,&key,"app",&ticket()).await.status(),202);
        let journal=door.devices.journal.lock().unwrap();
        let count:i64=journal.as_ref().unwrap().query_row("SELECT count(*) FROM recent WHERE person='owner' AND allowed=0",[],|r|r.get(0)).unwrap();
        assert!(count>=5);
        drop(journal);
        drop(st);
        let _=std::fs::remove_dir_all(root);
    }
}
