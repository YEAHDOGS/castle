//! The sealed channel's tests: shared vectors (app/src/lib/seal.test.js reads the same file),
//! records and the replay window, a whole exchange through the door's router with a client
//! written here, and the app's own client (app/src/lib/seal.js, run by node) against this box.

use super::*;
use crate::tests::{edge_req, test_box_with_door};

const VECTORS: &str = include_str!("seal-vectors.json");

fn b(s: &str) -> Vec<u8> {
    unhex(s).expect("hex")
}

fn arr<const N: usize>(s: &str) -> [u8; N] {
    b(s).try_into().expect("length")
}

/// Fixed inputs; outputs computed here and kept in seal-vectors.json, which the app's test
/// checks too. `CASTLE_SEAL_VECTORS=write cargo test seal` writes the file afresh.
fn computed() -> serde_json::Value {
    let identity: Vec<u8> = std::iter::once(4u8).chain(1..=64u8).collect();
    let ce: Vec<u8> = std::iter::once(4u8).chain((0..64u8).map(|i| i.wrapping_mul(3))).collect();
    let be: Vec<u8> = std::iter::once(4u8).chain((0..64u8).map(|i| i.wrapping_mul(7))).collect();
    let cn = [0x11u8; 32];
    let sid = [0x22u8; 16];
    let shared = [0x33u8; 32];
    let th = transcript("home", &identity, &ce, &cn, &be, &sid);
    let (c2s, s2c) = session_secrets(&shared, &th);
    let (rk, riv) = exchange_key(&c2s, &th, b"req", 1);
    let (sk, siv) = exchange_key(&s2c, &th, b"res", 1);
    let mut sealer = Sealer::new(&rk, &riv);
    let r0 = sealer.record(br#"{"m":"GET","p":"/home/api/v1/hello","h":[]}"#, true);
    let mut sealer = Sealer::new(&sk, &siv);
    let s0 = sealer.record(br#"{"s":200,"h":[]}"#, false);
    let s1 = sealer.record(b"hello", false);
    let s2 = sealer.record(b"", true);
    serde_json::json!({
        "castle": "home",
        "identity": hex(&identity),
        "ce": hex(&ce), "cn": hex(&cn), "be": hex(&be), "sid": hex(&sid), "shared": hex(&shared),
        "th": hex(&th),
        "c2s": hex(&c2s), "s2c": hex(&s2c),
        "req1": { "key": hex(&rk), "iv": hex(&riv) },
        "res1": { "key": hex(&sk), "iv": hex(&siv) },
        "device_message": hex(&device_message(&th)),
        "code": code_of(&identity),
        "request_records": hex(&r0),
        "response_records": hex(&[s0, s1, s2].concat()),
    })
}

#[test]
fn vectors_match_the_shared_file() {
    let now = computed();
    if std::env::var("CASTLE_SEAL_VECTORS").as_deref() == Ok("write") {
        let mut v = now.clone();
        // A device signature the app's test checks, made once.
        let (id, _) = Identity::generate().unwrap();
        let th = arr::<32>(now["th"].as_str().unwrap());
        v["device"] = serde_json::json!({ "key": hex(id.public()), "sig": hex(&id.sign(&device_message(&th))) });
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/door/seal-vectors.json");
        std::fs::write(path, serde_json::to_string_pretty(&v).unwrap() + "\n").unwrap();
        return;
    }
    let kept: serde_json::Value = serde_json::from_str(VECTORS).unwrap();
    for (k, v) in now.as_object().unwrap() {
        assert_eq!(&kept[k], v, "vector {k}");
    }
    let dev = &kept["device"];
    let msg = b(kept["device_message"].as_str().unwrap());
    assert!(verify_device(dev["key"].as_str().unwrap(), &msg, dev["sig"].as_str().unwrap()));
    assert!(!verify_device(dev["key"].as_str().unwrap(), b"something else", dev["sig"].as_str().unwrap()));
}

#[test]
fn records_open_in_order_and_refuse_tampering() {
    let (key, iv) = ([7u8; 32], [9u8; 12]);
    let big: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
    let mut s = Sealer::new(&key, &iv);
    let wire = [s.record(b"head", false), s.records(&big, true)].concat();
    // Whole, in any cut.
    for cut in [1usize, 7, 4096, 70_000, wire.len()] {
        let mut o = Opener::new(&key, &iv);
        let mut got = Vec::new();
        let mut last = false;
        for piece in wire.chunks(cut) {
            o.push(piece);
            while let Some((data, l)) = o.next().unwrap() {
                got.extend(data);
                last = l;
            }
        }
        assert!(last);
        assert_eq!(&got[..4], b"head");
        assert_eq!(&got[4..], &big[..]);
    }
    // One bit changed anywhere in a record: refused.
    for at in [5usize, 30, wire.len() - 1] {
        let mut bad = wire.clone();
        bad[at] ^= 1;
        let mut o = Opener::new(&key, &iv);
        o.push(&bad);
        let mut err = None;
        loop {
            match o.next() {
                Ok(Some(_)) => continue,
                Ok(None) => break,
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        assert_eq!(err, Some(OpenError::Forged), "bit {at}");
    }
    // Records swapped: refused (the nonce is the sequence number).
    let mut s = Sealer::new(&key, &iv);
    let (a, c) = (s.record(b"one", false), s.record(b"two", true));
    let mut o = Opener::new(&key, &iv);
    o.push(&[c.clone(), a.clone()].concat());
    assert_eq!(o.next(), Err(OpenError::Forged));
    // Cut before the last record: no last flag is ever seen.
    let mut o = Opener::new(&key, &iv);
    o.push(&a);
    assert_eq!(o.next().unwrap().map(|r| r.1), Some(false));
    assert_eq!(o.next(), Ok(None));
    // Anything after the last.
    let mut o = Opener::new(&key, &iv);
    o.push(&[a, c.clone(), c].concat());
    o.next().unwrap();
    o.next().unwrap();
    assert_eq!(o.next(), Err(OpenError::AfterLast));
    // Another exchange's key: refused.
    let mut s = Sealer::new(&[8u8; 32], &iv);
    let mut o = Opener::new(&key, &iv);
    o.push(&s.record(b"x", true));
    assert_eq!(o.next(), Err(OpenError::Forged));
}

#[test]
fn each_exchange_is_taken_once() {
    let mut s = Session { th: [0; 32], c2s: [0; 32], s2c: [0; 32], device: None, made: Instant::now(), used: Instant::now(), top: 0, seen: [0; (WINDOW / 64) as usize] };
    assert!(!s.take(0));
    assert!(s.take(1));
    assert!(!s.take(1));
    assert!(s.take(5));
    assert!(s.take(3), "out of order, inside the window");
    assert!(!s.take(3));
    assert!(s.take(2000));
    assert!(!s.take(5), "too far behind");
    assert!(s.take(2000 - WINDOW + 1));
    assert!(!s.take(2000 - WINDOW));
    assert!(s.take(5000));
    assert!(!s.take(2000));
}

#[test]
fn the_code_is_four_groups_and_follows_the_key() {
    let (a, _) = Identity::generate().unwrap();
    let (c, _) = Identity::generate().unwrap();
    let code = a.code();
    assert_eq!(code.len(), 19);
    assert_eq!(code.matches('-').count(), 3);
    assert_ne!(code, c.code());
    let dir = std::env::temp_dir().join(format!("castled-seal-key-{}", super::super::random_hex(6)));
    let first = Identity::load_or_make(&dir).unwrap();
    let again = Identity::load_or_make(&dir).unwrap();
    assert_eq!(first.public(), again.public(), "the key is kept");
    let _ = std::fs::remove_dir_all(dir);
}

// ---- A client, for the tests ----

pub(crate) struct TestClient {
    pub sid: [u8; SID_LEN],
    pub th: [u8; 32],
    c2s: [u8; 32],
    s2c: [u8; 32],
    pub identity: Vec<u8>,
}

pub(crate) fn client_hello() -> (agreement::EphemeralPrivateKey, Vec<u8>, [u8; 32], Vec<u8>) {
    let rng = SystemRandom::new();
    let eph = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
    let ce = eph.compute_public_key().unwrap().as_ref().to_vec();
    let mut cn = [0u8; 32];
    rng.fill(&mut cn).unwrap();
    let hello = [&[VERSION][..], &ce, &cn].concat();
    (eph, ce, cn, hello)
}

pub(crate) fn client_finish(castle: &str, eph: agreement::EphemeralPrivateKey, ce: &[u8], cn: &[u8], reply: &[u8]) -> Result<TestClient, &'static str> {
    if reply.len() != REPLY_LEN || reply[0] != VERSION {
        return Err("bad reply");
    }
    let identity = &reply[1..66];
    let be = &reply[66..131];
    let sid: [u8; SID_LEN] = reply[131..147].try_into().unwrap();
    let sig = &reply[147..];
    let th = transcript(castle, identity, ce, cn, be, &sid);
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, identity).verify(&th, sig).map_err(|_| "signature")?;
    let shared = agreement::agree_ephemeral(eph, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, be), |k| k.to_vec()).map_err(|_| "ecdh")?;
    let (c2s, s2c) = session_secrets(&shared, &th);
    Ok(TestClient { sid, th, c2s, s2c, identity: identity.to_vec() })
}

impl TestClient {
    pub fn request(&self, n: u64, head: serde_json::Value, body: Option<&[u8]>) -> Vec<u8> {
        let (k, iv) = exchange_key(&self.c2s, &self.th, b"req", n);
        let mut s = Sealer::new(&k, &iv);
        let mut out = [&[VERSION][..], &self.sid, &n.to_be_bytes()].concat();
        out.extend(s.record(head.to_string().as_bytes(), body.is_none()));
        if let Some(body) = body {
            out.extend(s.records(body, true));
        }
        out
    }

    pub fn response(&self, n: u64, wire: &[u8]) -> Result<(serde_json::Value, Vec<u8>), OpenError> {
        let (k, iv) = exchange_key(&self.s2c, &self.th, b"res", n);
        if wire.first() != Some(&VERSION) {
            return Err(OpenError::Malformed);
        }
        let mut o = Opener::new(&k, &iv);
        o.push(&wire[1..]);
        let (head, mut last) = o.next()?.ok_or(OpenError::Malformed)?;
        let head: serde_json::Value = serde_json::from_slice(&head).map_err(|_| OpenError::Malformed)?;
        let mut body = Vec::new();
        while !last {
            let (data, l) = o.next()?.ok_or(OpenError::Malformed)?;
            body.extend(data);
            last = l;
        }
        if o.pending() > 0 {
            return Err(OpenError::AfterLast);
        }
        Ok((head, body))
    }
}

async fn bytes_of(res: Response) -> Vec<u8> {
    axum::body::to_bytes(res.into_body(), 64 * 1024 * 1024).await.unwrap().to_vec()
}

#[tokio::test]
async fn a_whole_exchange_through_the_door_and_what_a_relay_cannot_do() {
    let root = std::env::temp_dir().join(format!("castled-seal-door-{}", super::super::random_hex(6)));
    std::fs::create_dir_all(root.join("Shared")).unwrap();
    let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", None);
    let door = st.door.as_ref().unwrap().clone();
    door.remember("cloud-sam", Some("owner")).unwrap();
    let send = |method: &str, uri: &str, body: Vec<u8>| {
        let req = edge_req(&key, method, uri).body(Body::from(body)).unwrap();
        super::super::router(st.clone()).oneshot(req)
    };

    // /hello tells who the box is (for an app talking to it directly).
    let hello: serde_json::Value = serde_json::from_slice(&bytes_of(send("GET", "/home/api/v1/hello", vec![]).await.unwrap()).await).unwrap();
    assert_eq!(hello["seal"]["castle"], "home");
    let pinned = hello["seal"]["key"].as_str().unwrap().to_string();

    // Handshake.
    let (eph, ce, cn, hi) = client_hello();
    let reply = bytes_of(send("POST", "/home/api/v1/seal/hello", hi).await.unwrap()).await;
    let c = client_finish("home", eph, &ce, &cn, &reply).unwrap();
    assert_eq!(hex(&c.identity), pinned, "the key the handshake proves is the one /hello names");

    // A relay that swaps in its own ephemeral key cannot keep the box's signature.
    let (eph2, ce2, cn2, hi2) = client_hello();
    let mut forged = bytes_of(send("POST", "/home/api/v1/seal/hello", hi2).await.unwrap()).await;
    let (_, fake_be, _, _) = client_hello();
    forged[66..131].copy_from_slice(&fake_be);
    assert_eq!(client_finish("home", eph2, &ce2, &cn2, &forged).err(), Some("signature"));

    // Sign in through the channel, as a device the box allowed (door/devices.rs), proven in the
    // channel's first request: the ticket, the challenge and the session travel sealed.
    let device = super::super::devices::tests::Client::new();
    device.trust(&st, "owner");
    let proof = serde_json::json!({ "k": device.key(), "s": device.sign_bytes(&device_message(&c.th)) });
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let ticket = super::super::mint_test_ticket(&key, "home", "cloud-sam", "sealednonce00001", now + 60, true);
    let begin = serde_json::json!({ "mode": "app", "t": ticket, "publicKey": device.key(), "device": "Phone" }).to_string();
    let enter = c.request(1, serde_json::json!({ "m": "POST", "p": "/home/api/v1/enter", "h": [["content-type", "application/json"]], "d": proof }), Some(begin.as_bytes()));
    let res = send("POST", "/home/api/v1/seal", enter.clone()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get(header::CONTENT_TYPE).unwrap(), "application/octet-stream");
    let (head, body) = c.response(1, &bytes_of(res).await).unwrap();
    assert_eq!(head["s"], 200, "{}", String::from_utf8_lossy(&body));
    let nonce = serde_json::from_slice::<serde_json::Value>(&body).unwrap()["nonce"].as_str().unwrap().to_string();
    let signed = serde_json::json!({ "nonce": nonce, "signature": device.sign_in("home", "app", &ticket, &nonce) }).to_string();
    let prove = c.request(10, serde_json::json!({ "m": "POST", "p": "/home/api/v1/prove", "h": [["content-type", "application/json"]] }), Some(signed.as_bytes()));
    let wire = bytes_of(send("POST", "/home/api/v1/seal", prove).await.unwrap()).await;
    let (head, body) = c.response(10, &wire).unwrap();
    assert_eq!(head["s"], 200, "{}", String::from_utf8_lossy(&body));
    let session = serde_json::from_slice::<serde_json::Value>(&body).unwrap()["session"].as_str().unwrap().to_string();
    assert!(!wire.windows(session.len()).any(|w| w == session.as_bytes()), "the session never shows on the wire");
    assert!(!enter.windows(ticket.len()).any(|w| w == ticket.as_bytes()), "nor the ticket");

    // The same request again (a replay by the relay): refused, and the box does nothing.
    let replay = send("POST", "/home/api/v1/seal", enter).await.unwrap();
    assert_eq!(replay.status(), StatusCode::FORBIDDEN);

    // Upload a file in records, and read part of it back (a range, as Theater asks).
    let file: Vec<u8> = (0..300_000u32).map(|i| (i * 7) as u8).collect();
    let auth = format!("Bearer {session}");
    let put = c.request(
        2,
        serde_json::json!({ "m": "PUT", "p": "/home/api/v1/upload?parent=Shared&name=film.bin", "h": [["authorization", auth], ["content-length", file.len().to_string()]] }),
        Some(&file),
    );
    let (head, body) = c.response(2, &bytes_of(send("POST", "/home/api/v1/seal", put).await.unwrap()).await).unwrap();
    assert_eq!(head["s"], 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(std::fs::read(root.join("Shared/film.bin")).unwrap(), file);
    let get = c.request(4, serde_json::json!({ "m": "GET", "p": "/home/api/v1/file?path=Shared/film.bin", "h": [["authorization", auth], ["range", "bytes=100000-199999"]] }), None);
    let (head, body) = c.response(4, &bytes_of(send("POST", "/home/api/v1/seal", get).await.unwrap()).await).unwrap();
    assert_eq!(head["s"], 206);
    assert_eq!(body, &file[100_000..200_000]);

    // Exchange 3 after 4: out of order is fine, once.
    let me = c.request(3, serde_json::json!({ "m": "GET", "p": "/home/api/v1/me", "h": [["authorization", auth]] }), None);
    let res = send("POST", "/home/api/v1/seal", me).await.unwrap();
    let (head, _) = c.response(3, &bytes_of(res).await).unwrap();
    assert_eq!(head["s"], 200);

    // A relay that changes one byte of a request: the box refuses before acting.
    let mut bad = c.request(5, serde_json::json!({ "m": "GET", "p": "/home/api/v1/me", "h": [["authorization", auth]] }), None);
    let last = bad.len() - 3;
    bad[last] ^= 0x40;
    assert_eq!(send("POST", "/home/api/v1/seal", bad).await.unwrap().status(), StatusCode::BAD_REQUEST);
    // ... or of an answer: the app finds out.
    let me = c.request(6, serde_json::json!({ "m": "GET", "p": "/home/api/v1/me", "h": [["authorization", auth]] }), None);
    let mut wire = bytes_of(send("POST", "/home/api/v1/seal", me).await.unwrap()).await;
    let at = wire.len() / 2;
    wire[at] ^= 1;
    assert_eq!(c.response(6, &wire).err(), Some(OpenError::Forged));
    // ... or hands one exchange's answer to another: it does not open.
    let me7 = c.request(7, serde_json::json!({ "m": "GET", "p": "/home/api/v1/me", "h": [["authorization", auth]] }), None);
    let wire7 = bytes_of(send("POST", "/home/api/v1/seal", me7).await.unwrap()).await;
    assert!(c.response(8, &wire7).is_err());

    // Headers the app may not set (who it is, where it came from) are the box's own.
    let spoof = c.request(9, serde_json::json!({ "m": "GET", "p": "/home/api/v1/hello", "h": [["x-forwarded-for", "10.0.0.1"], ["x-castle-device", "04aa"], ["host", "evil"]] }), None);
    let (head, _) = c.response(9, &bytes_of(send("POST", "/home/api/v1/seal", spoof).await.unwrap()).await).unwrap();
    assert_eq!(head["s"], 200);
    // Only this castle, never the channel inside itself.
    for p in ["/other/api/v1/hello", "/home/api/v1/seal", "/home/api/v1/seal/hello"] {
        let req = c.request(10 + p.len() as u64, serde_json::json!({ "m": "GET", "p": p, "h": [] }), None);
        let (head, _) = c.response(10 + p.len() as u64, &bytes_of(send("POST", "/home/api/v1/seal", req).await.unwrap()).await).unwrap();
        assert_eq!(head["s"], 404, "{p}");
    }

    // A session the box does not know (it restarted): "again", in plain words.
    let lost = TestClient { sid: [1; SID_LEN], ..c };
    let res = send("POST", "/home/api/v1/seal", lost.request(1, serde_json::json!({ "m": "GET", "p": "/home/api/v1/hello", "h": [] }), None)).await.unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(res.headers().get("x-castle-seal").unwrap(), "again");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_device_proves_itself_once_and_the_session_stays_its() {
    let root = std::env::temp_dir().join(format!("castled-seal-device-{}", super::super::random_hex(6)));
    std::fs::create_dir_all(root.join("Shared")).unwrap();
    let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", None);
    let send = |body: Vec<u8>, path: &str| super::super::router(st.clone()).oneshot(edge_req(&key, "POST", path).body(Body::from(body)).unwrap());
    let (eph, ce, cn, hi) = client_hello();
    let c = client_finish("home", eph, &ce, &cn, &bytes_of(send(hi, "/home/api/v1/seal/hello").await.unwrap()).await).unwrap();
    let (device, _) = Identity::generate().unwrap();
    let (other, _) = Identity::generate().unwrap();
    let proof = |id: &Identity| serde_json::json!({ "k": hex(id.public()), "s": hex(&id.sign(&device_message(&c.th))) });
    let head = |d: serde_json::Value| serde_json::json!({ "m": "GET", "p": "/home/api/v1/hello", "h": [], "d": d });
    // A signature over something else: refused.
    let wrong = serde_json::json!({ "k": hex(device.public()), "s": hex(&device.sign(b"not the transcript")) });
    assert_eq!(send(c.request(1, head(wrong), None), "/home/api/v1/seal").await.unwrap().status(), StatusCode::FORBIDDEN);
    // The right one: bound.
    assert_eq!(send(c.request(2, head(proof(&device)), None), "/home/api/v1/seal").await.unwrap().status(), StatusCode::OK);
    let sid = c.sid;
    assert_eq!(st.door.as_ref().unwrap().seal.sessions.lock().unwrap().get(&sid).unwrap().device.as_deref(), Some(hex(device.public()).as_str()));
    // Another device cannot take the session over, even with a good signature of its own.
    assert_eq!(send(c.request(3, head(proof(&other)), None), "/home/api/v1/seal").await.unwrap().status(), StatusCode::FORBIDDEN);
    let _ = std::fs::remove_dir_all(root);
}

/// The app's own client (app/src/lib/seal.js) against this box, over real HTTP: node runs
/// app/src/lib/seal.interop.mjs, which signs in, uploads, reads a range and proves a device key.
#[tokio::test]
async fn the_apps_client_talks_to_this_box() {
    let node = std::process::Command::new("node").arg("--version").output();
    if node.is_err() {
        eprintln!("node is not here: the app's client is not tried");
        return;
    }
    let root = std::env::temp_dir().join(format!("castled-seal-node-{}", super::super::random_hex(6)));
    std::fs::create_dir_all(root.join("Shared")).unwrap();
    let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", None);
    st.door.as_ref().unwrap().remember("cloud-sam", Some("owner")).unwrap();
    // The app's device key, allowed on the box (door/devices.rs) before it signs in.
    let device = super::super::devices::tests::Client::new();
    device.trust(&st, "owner");
    let pkcs8 = hex(device.pkcs8());
    // A pretend castle.dogs.red: signs each request as the edge does and hands it to the door.
    let door = super::super::router(st.clone());
    let edge_key = key.clone();
    let edge = Router::new().fallback(move |req: Request| {
        let door = door.clone();
        let key = edge_key.clone();
        async move {
            let (parts, body) = req.into_parts();
            let pq = parts.uri.path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
            let mut b = edge_req(&key, parts.method.as_str(), &pq);
            for (n, v) in parts.headers.iter() {
                if n != header::HOST {
                    b = b.header(n, v);
                }
            }
            door.oneshot(b.body(body).unwrap()).await.unwrap()
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, edge).await.unwrap() });
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let ticket = super::super::mint_test_ticket(&key, "home", "cloud-sam", "nodeticketnonce1", now + 60, true);
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src/lib/seal.interop.mjs");
    let out = tokio::task::spawn_blocking(move || std::process::Command::new("node").arg(&script).arg(format!("http://{addr}/home")).arg(&ticket).arg(&pkcs8).output()).await.unwrap().unwrap();
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "node said: {said}\n{}", String::from_utf8_lossy(&out.stderr));
    let got: serde_json::Value = serde_json::from_str(said.lines().last().unwrap_or("{}")).unwrap();
    assert_eq!(got["hello"], "castle");
    assert_eq!(got["me"], 200);
    assert_eq!(got["range"], true);
    assert_eq!(got["pinned"], hex(st.door.as_ref().unwrap().seal.identity().unwrap().public()));
    assert_eq!(got["altered"], true, "a changed answer was caught");
    assert_eq!(got["changed"], true, "a box that is not the pinned one is refused");
    assert_eq!(got["put"], 200);
    let file = std::fs::read(root.join("Shared/from-node.bin")).unwrap();
    assert_eq!(file.len(), 200_000);
    // The device key the app proved is the one the box bound.
    let sessions = st.door.as_ref().unwrap().seal.sessions.lock().unwrap();
    assert!(sessions.values().any(|s| s.device.as_deref() == got["device"].as_str()), "device bound");
    assert_eq!(got["device"].as_str(), Some(device.key().as_str()));
    drop(sessions);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn what_the_transport_says_is_never_taken_from_inside() {
    for name in [
        "host",
        "forwarded",
        "x-real-ip",
        "true-client-ip",
        "x-forwarded-for",
        "cf-connecting-ip",
        "cf-ipcountry",
        "cf-access-authenticated-user-email",
        "x-castle-edge",
        "x-castle-place",
        "x-castle-device",
        "x-castle-person",
        "x-castle-person-name",
        "x-castle-seal",
        "tailscale-user-login",
        "cookie",
    ] {
        assert!(strip_inner(name), "{name}");
    }
    // What the app itself sends on its calls goes through.
    for name in ["authorization", "content-type", "castle-proof", "x-castle-door", "x-castle-time", "x-castle-master", "range"] {
        assert!(!strip_inner(name), "{name}");
    }
}

#[test]
fn a_flood_of_hellos_never_pushes_out_a_session_in_use() {
    let at = Instant::now();
    let session = |top: u64, made: Duration, used: Duration| Session {
        th: [0; 32],
        c2s: [0; 32],
        s2c: [0; 32],
        device: None,
        made: at - made,
        used: at - used,
        top,
        seen: [0; (WINDOW / 64) as usize],
    };
    let mut map = HashMap::new();
    // The person's own session: in use, but not for a while (the oldest "used" of all).
    map.insert([1; SID_LEN], session(5, Duration::from_secs(3000), Duration::from_secs(3000)));
    // Hellos nobody used, newer.
    map.insert([2; SID_LEN], session(0, Duration::from_secs(20), Duration::from_secs(20)));
    map.insert([3; SID_LEN], session(0, Duration::from_secs(10), Duration::from_secs(10)));
    assert_eq!(evictee(&map), Some([2; SID_LEN]), "the oldest never used goes first");
    map.remove(&[2; SID_LEN]);
    map.remove(&[3; SID_LEN]);
    map.insert([4; SID_LEN], session(1, Duration::from_secs(5), Duration::from_secs(1)));
    assert_eq!(evictee(&map), Some([1; SID_LEN]), "with none unused, the least recently used");
    // A device's session outlasts sessions used by no device, however recently they were used.
    map.get_mut(&[1; SID_LEN]).unwrap().device = Some("04ab".into());
    map.insert([5; SID_LEN], session(3, Duration::from_secs(5), Duration::from_secs(0)));
    assert_eq!(evictee(&map), Some([4; SID_LEN]), "the least recently used with no device first");
    map.remove(&[4; SID_LEN]);
    map.remove(&[5; SID_LEN]);
    assert_eq!(evictee(&map), Some([1; SID_LEN]), "only devices' sessions left: the least recently used");
}
