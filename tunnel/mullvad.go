// The Anonymous network of castle-net: the owner's own Mullvad account, as WireGuard inside
// this one process, so Castle needs no Mullvad app.
//
//	castle-tunnel mullvad -state DIR -run DIR
//
// It keeps one device registered on the owner's Mullvad account. The account number is
// only ever handed over to sign in (or to remove the device); it is used once and never
// written down. What is kept in -state, readable by this account alone: the device's
// WireGuard key, its tunnel addresses, its name, and the place chosen to come out at.
//
// The tunnel is userspace WireGuard (wireguard-go) on a network stack of its own (gVisor
// netstack): nothing on the machine uses it unless it asks this process to. There is no
// adapter, no route and no root. A download that asks for Mullvad and finds it down is
// told so; it never goes out any other way from here.
//
// Quantum-resistant: once the tunnel is up with the device's key, Mullvad's own library
// (wgephemeralpeer, GPL-3) agrees an ephemeral key and a pre-shared key with the relay
// over ML-KEM-1024 and Classic McEliece 460896, and the tunnel switches to them. A
// recording of today's traffic cannot be opened later by a quantum computer that breaks the
// key exchange WireGuard itself uses. If that step fails the tunnel is taken down, not left
// running without it.
//
// In -run (a folder only this account and Castle can read):
//
//	control.sock  one JSON line in, one out: status, login, logout, relays, connect, disconnect
//	fetch.sock    Castle's downloads: one JSON line asks for an address; the answer is one line
//	              with the status and headers, then the body (castled/src/downloads.rs)
//	mullvad.json  the tunnel's state for Castle to show, rewritten whenever it changes
//
// With -socks, a SOCKS5 door on loopback for the torrent client (socks.go).
package main

import (
	"bufio"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"math/rand/v2"
	"net"
	"net/http"
	"net/netip"
	"os"
	"os/signal"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"syscall"
	"time"

	"github.com/mullvad/wgephemeralpeer"
	"golang.zx2c4.com/wireguard/conn"
	"golang.zx2c4.com/wireguard/device"
	"golang.zx2c4.com/wireguard/tun/netstack"
	"golang.zx2c4.com/wireguard/wgctrl/wgtypes"
)

const (
	mullvadAPI      = "https://api.mullvad.net"
	amIMullvad      = "https://am.i.mullvad.net/json"
	mullvadPort     = 51820
	healthEvery     = 30 * time.Second
	staleHandshake  = 3 * time.Minute
	relaysFresh     = 6 * time.Hour
	maxRedirects    = 8
	headerTimeout   = 45 * time.Second
	controlLineMax  = 64 * 1024
	tunnelMTU       = 1280
	pqTimeout       = 20 * time.Second
	firstHandshake  = 15 * time.Second
	stateFile       = "mullvad.json"
	relaysCacheFile = "relays.json"
)

var mullvadDNS = netip.MustParseAddr("10.64.0.1")

// saved is what -state keeps between runs.
type saved struct {
	DeviceID   string `json:"deviceId"`
	DeviceName string `json:"deviceName"`
	PrivateKey string `json:"privateKey"`
	IPv4       string `json:"ipv4"`
	IPv6       string `json:"ipv6"`
	// Where to come out: a relay's name (se-got-wg-001), a city (se-got), a country (se), or "" for any.
	Place   string `json:"place"`
	Enabled bool   `json:"enabled"`
	Expiry  string `json:"expiry"`
}

// shown is what Castle reads (castled/src/downloads.rs, Tunnel).
type shown struct {
	SetUp      bool   `json:"setUp"`
	Up         bool   `json:"up"`
	Connecting bool   `json:"connecting"`
	Relay      string `json:"relay"`
	Location   string `json:"location"`
	Quantum    bool   `json:"quantum"`
	Since      int64  `json:"since"`
	ExitIP     string `json:"exitIp"`
	Problem    string `json:"problem"`
	DeviceName string `json:"deviceName"`
	Place      string `json:"place"`
	Expiry     string `json:"expiry"`
	Enabled    bool   `json:"enabled"`
}

type relay struct {
	Hostname   string `json:"hostname"`
	Location   string `json:"location"`
	Active     bool   `json:"active"`
	Owned      bool   `json:"owned"`
	PublicKey  string `json:"public_key"`
	IPv4AddrIn string `json:"ipv4_addr_in"`
	Weight     int    `json:"weight"`
}

type place struct {
	Country string `json:"country"`
	City    string `json:"city"`
}

type relayList struct {
	Locations map[string]place `json:"locations"`
	Wireguard struct {
		Relays []relay `json:"relays"`
	} `json:"wireguard"`
	Fetched int64 `json:"fetched"`
}

type anon struct {
	mu      sync.Mutex
	state   string // -state
	run     string // -run
	saved   saved
	show    shown
	relays  *relayList
	dev     *device.Device
	tnet    *netstack.Net
	current relay
	home    *http.Client // the plain connection: Mullvad's API, never downloads
}

func runMullvad(args []string) {
	fs := flag.NewFlagSet("mullvad", flag.ExitOnError)
	stateDir := fs.String("state", "", "folder that keeps the device key (required)")
	runDir := fs.String("run", "", "folder for the sockets and the status file (required)")
	socksAddr := fs.String("socks", "", "a loopback address for the SOCKS5 door into the tunnel (socks.go); off when empty")
	socksKey := fs.String("socks-key", "", "file holding the SOCKS5 password (the name is castle)")
	_ = fs.Parse(args)
	if *stateDir == "" || *runDir == "" {
		fmt.Fprintln(os.Stderr, "castle-tunnel mullvad needs -state and -run")
		os.Exit(2)
	}
	for _, dir := range []string{*stateDir, *runDir} {
		if err := os.MkdirAll(dir, 0o700); err != nil {
			fmt.Fprintln(os.Stderr, "could not make", dir, err)
			os.Exit(1)
		}
	}
	a := &anon{state: *stateDir, run: *runDir, home: &http.Client{Timeout: 30 * time.Second}}
	if raw, err := os.ReadFile(filepath.Join(a.state, stateFile)); err == nil {
		_ = json.Unmarshal(raw, &a.saved)
	}
	if raw, err := os.ReadFile(filepath.Join(a.state, relaysCacheFile)); err == nil {
		var list relayList
		if json.Unmarshal(raw, &list) == nil {
			a.relays = &list
		}
	}
	a.show = shown{SetUp: a.saved.DeviceID != "", DeviceName: a.saved.DeviceName, Place: a.saved.Place, Expiry: a.saved.Expiry, Enabled: a.saved.Enabled}
	a.publish()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	control, err := listenUnix(filepath.Join(a.run, "control.sock"))
	if err != nil {
		fmt.Fprintln(os.Stderr, "control socket:", err)
		os.Exit(1)
	}
	fetch, err := listenUnix(filepath.Join(a.run, "fetch.sock"))
	if err != nil {
		fmt.Fprintln(os.Stderr, "fetch socket:", err)
		os.Exit(1)
	}
	go serve(control, a.control)
	go serve(fetch, a.fetch)
	if *socksAddr != "" {
		door, err := a.socksDoor(*socksAddr, *socksKey)
		if err != nil {
			fmt.Fprintln(os.Stderr, "socks door:", err)
			os.Exit(1)
		}
		defer door.Close()
	}
	if a.saved.Enabled && a.saved.DeviceID != "" {
		go a.connectLogged()
	}
	go a.watch(ctx)
	<-ctx.Done()
	_ = control.Close()
	_ = fetch.Close()
	a.mu.Lock()
	a.down("")
	a.mu.Unlock()
	a.publish()
}

// socksDoor opens the SOCKS5 door (socks.go) on a loopback address only.
func (a *anon) socksDoor(addr, keyFile string) (net.Listener, error) {
	ap, err := netip.ParseAddrPort(addr)
	if err != nil || !ap.Addr().IsLoopback() {
		return nil, errors.New("the SOCKS5 door listens on a loopback address only, such as 127.0.0.1:9050")
	}
	raw, err := os.ReadFile(keyFile)
	if err != nil {
		return nil, fmt.Errorf("the SOCKS5 password file: %w", err)
	}
	pass := strings.TrimSpace(string(raw))
	if len(pass) < 16 || len(pass) > 255 {
		return nil, errors.New("the SOCKS5 password must be 16 to 255 characters")
	}
	ln, err := net.Listen("tcp", ap.String())
	if err != nil {
		return nil, err
	}
	s := &socksServer{pass: pass, way: func() socksNet {
		a.mu.Lock()
		defer a.mu.Unlock()
		if a.tnet == nil {
			return nil
		}
		return tunnelWay{a.tnet}
	}}
	go s.serve(ln)
	return ln, nil
}

// tunnelWay is the tunnel's own network stack, as the SOCKS5 door uses it.
type tunnelWay struct{ t *netstack.Net }

func (w tunnelWay) DialContext(ctx context.Context, network, address string) (net.Conn, error) {
	return w.t.DialContext(ctx, network, address)
}

func (w tunnelWay) LookupContextHost(ctx context.Context, host string) ([]string, error) {
	return w.t.LookupContextHost(ctx, host)
}

func (w tunnelWay) ListenUDP4() (net.PacketConn, error) {
	return w.t.ListenUDPAddrPort(netip.AddrPortFrom(netip.IPv4Unspecified(), 0))
}

func listenUnix(path string) (net.Listener, error) {
	_ = os.Remove(path)
	ln, err := net.Listen("unix", path)
	if err != nil {
		return nil, err
	}
	// The owner of this process (and nobody else) may connect: Castle runs as the same account.
	return ln, os.Chmod(path, 0o600)
}

func serve(ln net.Listener, handle func(net.Conn)) {
	for {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		go func() {
			defer c.Close()
			handle(c)
		}()
	}
}

// ---- What Castle reads ----

func (a *anon) publish() {
	a.mu.Lock()
	s := a.show
	a.mu.Unlock()
	raw, _ := json.Marshal(s)
	tmp := filepath.Join(a.run, "mullvad.json.tmp")
	if os.WriteFile(tmp, raw, 0o640) == nil {
		_ = os.Rename(tmp, filepath.Join(a.run, "mullvad.json"))
	}
}

func (a *anon) keep() error {
	raw, _ := json.MarshalIndent(a.saved, "", "  ")
	tmp := filepath.Join(a.state, stateFile+".tmp")
	if err := os.WriteFile(tmp, raw, 0o600); err != nil {
		return err
	}
	return os.Rename(tmp, filepath.Join(a.state, stateFile))
}

// ---- Control: one JSON line in, one out ----

type ask struct {
	Op      string `json:"op"`
	Account string `json:"account"`
	Place   string `json:"place"`
	Replace string `json:"replace"`
}

func (a *anon) control(c net.Conn) {
	_ = c.SetDeadline(time.Now().Add(2 * time.Minute))
	line, err := bufio.NewReaderSize(io.LimitReader(c, controlLineMax), 4096).ReadString('\n')
	if err != nil && line == "" {
		return
	}
	var q ask
	answer := map[string]any{}
	if json.Unmarshal([]byte(line), &q) != nil {
		answer["error"] = "castle-net did not understand that"
	} else if res, err := a.do(q); err != nil {
		answer["error"] = err.Error()
		if res != nil {
			answer["devices"] = res
		}
	} else if res != nil {
		answer["result"] = res
	}
	a.mu.Lock()
	answer["status"] = a.show
	a.mu.Unlock()
	_ = json.NewEncoder(c).Encode(answer)
}

func (a *anon) do(q ask) (any, error) {
	switch q.Op {
	case "status":
		return nil, nil
	case "relays":
		list, err := a.relayList(false)
		if err != nil {
			return nil, err
		}
		return placesOf(list), nil
	case "login":
		return a.login(q.Account, q.Replace)
	case "logout":
		return nil, a.logout(q.Account)
	case "connect":
		a.mu.Lock()
		// A place given is kept; "any" lets Mullvad's weights choose.
		if q.Place == "any" {
			a.saved.Place = ""
		} else if q.Place != "" {
			a.saved.Place = cleanPlace(q.Place)
		}
		a.saved.Enabled = true
		_ = a.keep()
		a.mu.Unlock()
		return nil, a.connect()
	case "disconnect":
		a.mu.Lock()
		a.saved.Enabled = false
		_ = a.keep()
		a.down("")
		a.show.Enabled = false
		a.mu.Unlock()
		a.publish()
		return nil, nil
	}
	return nil, errors.New("castle-net does not know that")
}

func cleanPlace(p string) string {
	p = strings.ToLower(strings.TrimSpace(p))
	for _, r := range p {
		if !(r >= 'a' && r <= 'z' || r >= '0' && r <= '9' || r == '-') {
			return ""
		}
	}
	return p
}

// ---- The account: sign in, sign out ----

type mvDevice struct {
	ID     string `json:"id"`
	Name   string `json:"name"`
	Pubkey string `json:"pubkey"`
	IPv4   string `json:"ipv4_address"`
	IPv6   string `json:"ipv6_address"`
	Create string `json:"created"`
}

func (a *anon) token(account string) (string, error) {
	digits := strings.Map(func(r rune) rune {
		if r >= '0' && r <= '9' {
			return r
		}
		return -1
	}, account)
	if len(digits) < 10 || len(digits) > 20 {
		return "", errors.New("a Mullvad account number is 16 digits")
	}
	body, _ := json.Marshal(map[string]string{"account_number": digits})
	var got struct {
		AccessToken string `json:"access_token"`
	}
	if err := a.api("POST", "/auth/v1/token", "", body, &got); err != nil {
		return "", err
	}
	if got.AccessToken == "" {
		return "", errors.New("Mullvad did not accept that account number")
	}
	return got.AccessToken, nil
}

func (a *anon) api(method, path, token string, body []byte, into any) error {
	req, err := http.NewRequest(method, mullvadAPI+path, strings.NewReader(string(body)))
	if err != nil {
		return err
	}
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json")
	if token != "" {
		req.Header.Set("Authorization", "Bearer "+token)
	}
	res, err := a.home.Do(req)
	if err != nil {
		return errors.New("Mullvad's servers could not be reached")
	}
	defer res.Body.Close()
	raw, _ := io.ReadAll(io.LimitReader(res.Body, 4<<20))
	if res.StatusCode >= 300 {
		var said struct {
			Code   string `json:"code"`
			Detail string `json:"detail"`
		}
		_ = json.Unmarshal(raw, &said)
		switch {
		case said.Code == "MAX_DEVICES_REACHED" || strings.Contains(strings.ToLower(said.Detail), "maximum"):
			return errMaxDevices
		case res.StatusCode == 401 || res.StatusCode == 403 || said.Code == "INVALID_ACCOUNT":
			return errors.New("Mullvad did not accept that account number")
		case said.Detail != "":
			return fmt.Errorf("Mullvad said: %s", said.Detail)
		}
		return fmt.Errorf("Mullvad answered %d", res.StatusCode)
	}
	if into != nil && len(raw) > 0 {
		return json.Unmarshal(raw, into)
	}
	return nil
}

var errMaxDevices = errors.New("the account already has its 5 devices: choose one to replace")

// login registers this machine as a device on the account. When the account is full, the
// devices are returned so the owner can choose one to replace (Replace = its id).
func (a *anon) login(account, replace string) (any, error) {
	token, err := a.token(account)
	if err != nil {
		return nil, err
	}
	if replace != "" {
		if err := a.api("DELETE", "/accounts/v1/devices/"+replace, token, nil, nil); err != nil {
			return nil, fmt.Errorf("the device could not be replaced: %w", err)
		}
	}
	a.mu.Lock()
	old := a.saved.DeviceID
	a.mu.Unlock()
	if old != "" {
		// Signing in again replaces this machine's own device, never another one.
		_ = a.api("DELETE", "/accounts/v1/devices/"+old, token, nil, nil)
	}
	key, err := wgtypes.GeneratePrivateKey()
	if err != nil {
		return nil, err
	}
	body, _ := json.Marshal(map[string]any{"pubkey": key.PublicKey().String(), "hijack_dns": false})
	var dev mvDevice
	if err := a.api("POST", "/accounts/v1/devices", token, body, &dev); err != nil {
		if errors.Is(err, errMaxDevices) {
			var list []mvDevice
			if a.api("GET", "/accounts/v1/devices", token, nil, &list) == nil {
				devices := make([]map[string]string, 0, len(list))
				for _, d := range list {
					devices = append(devices, map[string]string{"id": d.ID, "name": d.Name, "created": d.Create})
				}
				return devices, err
			}
		}
		return nil, err
	}
	var me struct {
		Expiry string `json:"expiry"`
	}
	_ = a.api("GET", "/accounts/v1/accounts/me", token, nil, &me)
	a.mu.Lock()
	a.down("")
	a.saved.DeviceID, a.saved.DeviceName = dev.ID, dev.Name
	a.saved.PrivateKey = key.String()
	a.saved.IPv4, a.saved.IPv6 = dev.IPv4, dev.IPv6
	a.saved.Expiry = me.Expiry
	a.saved.Enabled = true
	err = a.keep()
	a.show = shown{SetUp: true, DeviceName: dev.Name, Place: a.saved.Place, Expiry: me.Expiry, Enabled: true}
	a.mu.Unlock()
	a.publish()
	if err != nil {
		return nil, fmt.Errorf("the device key could not be kept: %w", err)
	}
	go a.connectLogged()
	return map[string]string{"deviceName": dev.Name, "expiry": me.Expiry}, nil
}

// logout forgets this machine's device; with the account number it also removes it from the account.
func (a *anon) logout(account string) error {
	a.mu.Lock()
	id := a.saved.DeviceID
	a.mu.Unlock()
	if account != "" && id != "" {
		token, err := a.token(account)
		if err != nil {
			return err
		}
		if err := a.api("DELETE", "/accounts/v1/devices/"+id, token, nil, nil); err != nil {
			return err
		}
	}
	a.mu.Lock()
	a.down("")
	a.saved = saved{}
	_ = a.keep()
	a.show = shown{}
	a.mu.Unlock()
	a.publish()
	return nil
}

// ---- Relays ----

func (a *anon) relayList(fresh bool) (*relayList, error) {
	a.mu.Lock()
	have := a.relays
	a.mu.Unlock()
	if have != nil && !fresh && time.Since(time.Unix(have.Fetched, 0)) < relaysFresh {
		return have, nil
	}
	var list relayList
	if err := a.api("GET", "/app/v1/relays", "", nil, &list); err != nil {
		if have != nil {
			return have, nil
		}
		return nil, err
	}
	list.Fetched = time.Now().Unix()
	raw, _ := json.Marshal(list)
	_ = os.WriteFile(filepath.Join(a.state, relaysCacheFile), raw, 0o600)
	a.mu.Lock()
	a.relays = &list
	a.mu.Unlock()
	return &list, nil
}

type placeView struct {
	Code    string `json:"code"`
	Country string `json:"country"`
	City    string `json:"city"`
	Relays  int    `json:"relays"`
}

func placesOf(list *relayList) []placeView {
	count := map[string]int{}
	for _, r := range list.Wireguard.Relays {
		if r.Active {
			count[r.Location]++
		}
	}
	var out []placeView
	for code, n := range count {
		p := list.Locations[code]
		out = append(out, placeView{Code: code, Country: p.Country, City: p.City, Relays: n})
	}
	sort.Slice(out, func(i, j int) bool {
		if out[i].Country != out[j].Country {
			return out[i].Country < out[j].Country
		}
		return out[i].City < out[j].City
	})
	return out
}

// pick chooses an active relay for a place: a relay's name, a city ("se-got"), a country ("se"), or any.
func pick(list *relayList, want string) (relay, error) {
	var fit []relay
	for _, r := range list.Wireguard.Relays {
		if !r.Active || r.PublicKey == "" || r.IPv4AddrIn == "" {
			continue
		}
		if want == "" || r.Hostname == want || r.Location == want || strings.HasPrefix(r.Location, want+"-") {
			fit = append(fit, r)
		}
	}
	if len(fit) == 0 {
		return relay{}, fmt.Errorf("Mullvad has no working relay at %q", want)
	}
	// Mullvad's own servers first, then by the weight Mullvad gives each.
	owned := fit[:0:0]
	for _, r := range fit {
		if r.Owned {
			owned = append(owned, r)
		}
	}
	if len(owned) > 0 {
		fit = owned
	}
	total := 0
	for _, r := range fit {
		total += max(r.Weight, 1)
	}
	n := rand.IntN(total)
	for _, r := range fit {
		n -= max(r.Weight, 1)
		if n < 0 {
			return r, nil
		}
	}
	return fit[0], nil
}

// ---- The tunnel ----

func (a *anon) connectLogged() {
	if err := a.connect(); err != nil {
		fmt.Fprintln(os.Stderr, "mullvad:", err)
	}
}

func (a *anon) connect() error {
	a.mu.Lock()
	if a.saved.DeviceID == "" {
		a.mu.Unlock()
		return errors.New("sign in to Mullvad first")
	}
	a.down("")
	a.show.Connecting, a.show.Problem = true, ""
	s := a.saved
	a.mu.Unlock()
	a.publish()

	fail := func(err error) error {
		a.mu.Lock()
		a.down(err.Error())
		a.mu.Unlock()
		a.publish()
		return err
	}
	list, err := a.relayList(false)
	if err != nil {
		return fail(fmt.Errorf("the list of Mullvad's relays could not be read: %w", err))
	}
	r, err := pick(list, s.Place)
	if err != nil {
		return fail(err)
	}
	key, err := wgtypes.ParseKey(s.PrivateKey)
	if err != nil {
		return fail(errors.New("the device key is damaged: sign in to Mullvad again"))
	}
	peer, err := wgtypes.ParseKey(r.PublicKey)
	if err != nil {
		return fail(errors.New("Mullvad listed a relay with a broken key"))
	}
	var addrs []netip.Addr
	for _, cidr := range []string{s.IPv4, s.IPv6} {
		if p, err := netip.ParsePrefix(cidr); err == nil {
			addrs = append(addrs, p.Addr())
		}
	}
	if len(addrs) == 0 {
		return fail(errors.New("Mullvad gave this device no tunnel address: sign in again"))
	}
	tun, tnet, err := netstack.CreateNetTUN(addrs, []netip.Addr{mullvadDNS}, tunnelMTU)
	if err != nil {
		return fail(fmt.Errorf("the tunnel could not be made: %w", err))
	}
	dev := device.NewDevice(tun, conn.NewDefaultBind(), device.NewLogger(device.LogLevelSilent, ""))
	endpoint := netip.AddrPortFrom(netip.MustParseAddr(r.IPv4AddrIn), mullvadPort)
	if err := dev.IpcSet(wgConfig(key, peer, nil, endpoint)); err != nil {
		dev.Close()
		return fail(fmt.Errorf("the tunnel could not be set up: %w", err))
	}
	if err := dev.Up(); err != nil {
		dev.Close()
		return fail(fmt.Errorf("the tunnel did not come up: %w", err))
	}
	// Quantum resistance before anything else uses the tunnel.
	if err := quantum(dev, tnet, key, peer, endpoint); err != nil {
		dev.Close()
		return fail(fmt.Errorf("the quantum-resistant handshake failed, so the tunnel was closed: %w", err))
	}
	a.mu.Lock()
	a.dev, a.tnet, a.current = dev, tnet, r
	loc := list.Locations[r.Location]
	a.show = shown{
		SetUp: true, Up: true, Relay: r.Hostname, Location: strings.Trim(loc.City+", "+loc.Country, ", "), Quantum: true,
		Since: time.Now().UnixMilli(), DeviceName: s.DeviceName, Place: s.Place, Expiry: s.Expiry, Enabled: true,
	}
	a.mu.Unlock()
	a.publish()
	go a.confirmExit()
	return nil
}

func wgConfig(key, peer wgtypes.Key, psk *wgtypes.Key, endpoint netip.AddrPort) string {
	var b strings.Builder
	fmt.Fprintf(&b, "private_key=%s\nreplace_peers=true\npublic_key=%s\n", hex.EncodeToString(key[:]), hex.EncodeToString(peer[:]))
	if psk != nil {
		fmt.Fprintf(&b, "preshared_key=%s\n", hex.EncodeToString(psk[:]))
	}
	fmt.Fprintf(&b, "endpoint=%s\nallowed_ip=0.0.0.0/0\nallowed_ip=::/0\npersistent_keepalive_interval=25\n", endpoint.String())
	return b.String()
}

// quantum asks the relay, over the tunnel, for an ephemeral peer guarded by ML-KEM-1024 and
// Classic McEliece, then moves the tunnel onto that key and its pre-shared key. Mullvad's
// library dials the relay's API itself, so it is given a door on this machine's loopback that
// leads into the tunnel and nowhere else, open only for the handshake.
func quantum(dev *device.Device, tnet *netstack.Net, key, peer wgtypes.Key, endpoint netip.AddrPort) error {
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		return err
	}
	defer ln.Close()
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() {
				defer c.Close()
				ctx, cancel := context.WithTimeout(context.Background(), pqTimeout)
				defer cancel()
				up, err := tnet.DialContextTCPAddrPort(ctx, wgephemeralpeer.DefaultAPIAddress)
				if err != nil {
					return
				}
				defer up.Close()
				go func() { _, _ = io.Copy(up, c) }()
				_, _ = io.Copy(c, up)
			}()
		}
	}()
	door, err := netip.ParseAddrPort(ln.Addr().String())
	if err != nil {
		return err
	}
	ephemeral, err := wgtypes.GeneratePrivateKey()
	if err != nil {
		return err
	}
	public, ephemeralPublic := key.PublicKey(), ephemeral.PublicKey()
	psk, err := wgephemeralpeer.Register(&public, &ephemeralPublic,
		wgephemeralpeer.WithAPIAddress(door),
		wgephemeralpeer.WithMLKEM1024(),
		wgephemeralpeer.WithMcEliece460896Round3(),
	)
	if err != nil {
		return err
	}
	if psk == nil {
		return errors.New("the relay agreed no pre-shared key")
	}
	if err := dev.IpcSet(wgConfig(ephemeral, peer, psk, endpoint)); err != nil {
		return err
	}
	// The new key must complete a handshake before the tunnel counts as up.
	deadline := time.Now().Add(firstHandshake)
	ctx, cancel := context.WithTimeout(context.Background(), firstHandshake)
	defer cancel()
	for time.Now().Before(deadline) {
		if c, err := tnet.DialContextTCPAddrPort(ctx, wgephemeralpeer.DefaultAPIAddress); err == nil {
			c.Close()
			return nil
		}
		time.Sleep(500 * time.Millisecond)
	}
	return errors.New("the relay did not answer on the new key")
}

// down closes the tunnel. Called with a.mu held.
func (a *anon) down(problem string) {
	if a.dev != nil {
		a.dev.Close()
	}
	a.dev, a.tnet = nil, nil
	a.show.Up, a.show.Connecting, a.show.Quantum = false, false, false
	a.show.Relay, a.show.Location, a.show.ExitIP, a.show.Since = "", "", "", 0
	a.show.Problem = problem
	a.show.SetUp = a.saved.DeviceID != ""
	a.show.Enabled = a.saved.Enabled
}

// confirmExit asks Mullvad, through the tunnel, where the box seems to be from now.
func (a *anon) confirmExit() {
	client := a.tunnelClient()
	if client == nil {
		return
	}
	res, err := client.Get(amIMullvad)
	if err != nil {
		return
	}
	defer res.Body.Close()
	var said struct {
		IP     string `json:"ip"`
		Exit   bool   `json:"mullvad_exit_ip"`
		City   string `json:"city"`
		Country string `json:"country"`
	}
	if json.NewDecoder(io.LimitReader(res.Body, 64<<10)).Decode(&said) != nil {
		return
	}
	a.mu.Lock()
	if said.Exit {
		a.show.ExitIP = said.IP
	} else {
		a.show.Problem = "Mullvad says this traffic is not coming out of its servers"
	}
	a.mu.Unlock()
	a.publish()
}

// watch keeps the tunnel up: a handshake older than staleHandshake means it is gone.
func (a *anon) watch(ctx context.Context) {
	t := time.NewTicker(healthEvery)
	defer t.Stop()
	for {
		select {
		case <-ctx.Done():
			return
		case <-t.C:
		}
		a.mu.Lock()
		dev, enabled, set := a.dev, a.saved.Enabled, a.saved.DeviceID != ""
		a.mu.Unlock()
		if !enabled || !set {
			continue
		}
		if dev == nil || handshakeAge(dev) > staleHandshake {
			a.connectLogged()
		}
	}
}

func handshakeAge(dev *device.Device) time.Duration {
	cfg, err := dev.IpcGet()
	if err != nil {
		return time.Hour
	}
	for _, line := range strings.Split(cfg, "\n") {
		if v, ok := strings.CutPrefix(line, "last_handshake_time_sec="); ok {
			sec, _ := strconv.ParseInt(v, 10, 64)
			if sec == 0 {
				return time.Hour
			}
			return time.Since(time.Unix(sec, 0))
		}
	}
	return time.Hour
}

// ---- Downloads through the tunnel ----

// tunnelClient is an HTTP client whose every connection goes through the tunnel, resolving
// names with Mullvad's DNS inside it. Nil when the tunnel is down.
func (a *anon) tunnelClient() *http.Client {
	a.mu.Lock()
	tnet := a.tnet
	a.mu.Unlock()
	if tnet == nil {
		return nil
	}
	dial := func(ctx context.Context, network, addr string) (net.Conn, error) {
		host, port, err := net.SplitHostPort(addr)
		if err != nil {
			return nil, err
		}
		ips, err := tnet.LookupContextHost(ctx, host)
		if err != nil || len(ips) == 0 {
			return nil, fmt.Errorf("%s could not be found", host)
		}
		for _, raw := range ips {
			ip, err := netip.ParseAddr(raw)
			if err != nil || !public(ip) {
				return nil, errors.New("that address is not on the internet")
			}
		}
		return tnet.DialContext(ctx, "tcp", net.JoinHostPort(ips[0], port))
	}
	return &http.Client{
		Transport: &http.Transport{
			DialContext:           dial,
			Proxy:                 nil,
			ForceAttemptHTTP2:     true,
			TLSHandshakeTimeout:   20 * time.Second,
			ResponseHeaderTimeout: headerTimeout,
			// The bytes as the server sent them: the size it said is the size that comes.
			DisableCompression: true,
		},
		CheckRedirect: func(req *http.Request, via []*http.Request) error {
			if len(via) > maxRedirects {
				return errors.New("the address kept sending the download somewhere else")
			}
			if req.URL.Scheme != "http" && req.URL.Scheme != "https" {
				return errors.New("only http and https addresses can be downloaded")
			}
			return nil
		},
	}
}

func public(ip netip.Addr) bool {
	ip = ip.Unmap()
	if ip.IsLoopback() || ip.IsPrivate() || ip.IsLinkLocalUnicast() || ip.IsLinkLocalMulticast() || ip.IsMulticast() || ip.IsUnspecified() {
		return false
	}
	// 100.64.0.0/10 (carrier-grade NAT, and Tailscale) is not the internet either.
	return !netip.MustParsePrefix("100.64.0.0/10").Contains(ip)
}

type fetchAsk struct {
	Method string `json:"method"`
	URL    string `json:"url"`
	From   uint64 `json:"from"`
}

type fetchHead struct {
	Status   int         `json:"status"`
	FinalURL string      `json:"final_url"`
	Headers  [][2]string `json:"headers"`
	Problem  string      `json:"problem"`
}

func (a *anon) fetch(c net.Conn) {
	r := bufio.NewReader(c)
	line, err := r.ReadString('\n')
	if err != nil {
		return
	}
	enc := json.NewEncoder(c)
	var q fetchAsk
	if json.Unmarshal([]byte(line), &q) != nil {
		_ = enc.Encode(fetchHead{Problem: "the tunnel did not understand the ask"})
		return
	}
	client := a.tunnelClient()
	if client == nil {
		_ = enc.Encode(fetchHead{Problem: "the Mullvad tunnel is not connected"})
		return
	}
	method := q.Method
	if method == "PROBE" {
		method = "GET"
	}
	if method != "GET" && method != "HEAD" {
		_ = enc.Encode(fetchHead{Problem: "only GET and HEAD go through the tunnel"})
		return
	}
	req, err := http.NewRequest(method, q.URL, nil)
	if err != nil || (req.URL.Scheme != "http" && req.URL.Scheme != "https") {
		_ = enc.Encode(fetchHead{Problem: "that is not a web address"})
		return
	}
	req.Header.Set("User-Agent", "Mozilla/5.0 (compatible; Castle; +https://castle.dogs.red)")
	req.Header.Set("Accept", "*/*")
	switch {
	case q.Method == "PROBE":
		req.Header.Set("Range", "bytes=0-0")
	case q.From > 0:
		req.Header.Set("Range", "bytes="+strconv.FormatUint(q.From, 10)+"-")
	}
	res, err := client.Do(req)
	if err != nil {
		_ = enc.Encode(fetchHead{Problem: "the server could not be reached through Mullvad: " + plain(err)})
		return
	}
	defer res.Body.Close()
	head := fetchHead{Status: res.StatusCode, FinalURL: res.Request.URL.String()}
	for k, vs := range res.Header {
		for _, v := range vs {
			head.Headers = append(head.Headers, [2]string{k, v})
		}
	}
	if enc.Encode(head) != nil {
		return
	}
	switch q.Method {
	case "HEAD":
	case "PROBE":
		_, _ = io.CopyN(c, res.Body, 1)
	default:
		_, _ = io.Copy(c, res.Body)
	}
}

func plain(err error) string {
	var dns *net.DNSError
	if errors.As(err, &dns) {
		return "the name could not be found"
	}
	msg := err.Error()
	if i := strings.LastIndex(msg, ": "); i >= 0 {
		msg = msg[i+2:]
	}
	return msg
}
