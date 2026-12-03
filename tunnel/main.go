// castle-tunnel is the private tunnel that lives inside the Castle apps, so
// a device needs nothing installed but Castle to reach its box from
// outside the house. It runs Tailscale's own engine (tsnet) in this one
// process: no Tailscale app, no system network adapter, nothing opened on
// the home router.
//
// The app starts it and reads one JSON object per line on stdout:
//
//	{"event":"login","url":"https://login.tailscale.com/a/..."}  first run only: open this to add the device
//	{"event":"ready","listen":"127.0.0.1:53111"}                  the app talks to this address from now on
//	{"event":"error","message":"..."}                             said in plain words; the helper exits after a fatal one
//
// Everything sent to the listen address goes to the box (-box) through the
// tunnel. The device's tunnel identity is kept in -state, so the login
// link appears only once per device.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"net"
	"net/http"
	"net/url"
	"os"
	"os/signal"
	"strings"
	"sync"
	"time"

	"tailscale.com/ipn"
	"tailscale.com/tsnet"
)

var out = struct {
	sync.Mutex
	enc *json.Encoder
}{enc: json.NewEncoder(os.Stdout)}

func say(fields map[string]string) {
	out.Lock()
	defer out.Unlock()
	_ = out.enc.Encode(fields)
}

func fail(msg string) {
	say(map[string]string{"event": "error", "message": msg})
	os.Exit(1)
}

func main() {
	// castle-tunnel mullvad ...: the Anonymous network (mullvad.go). Without it, the
	// Private network to the box, as before.
	if len(os.Args) > 1 && os.Args[1] == "mullvad" {
		runMullvad(os.Args[2:])
		return
	}
	state := flag.String("state", "", "folder that keeps this device's tunnel identity (required)")
	box := flag.String("box", "", "the box's address on the tunnel, e.g. https://box.example.ts.net (required)")
	name := flag.String("name", "castle-device", "how this device is named on the tunnel")
	listen := flag.String("listen", "127.0.0.1:0", "local address the app talks to; port 0 picks a free one")
	flag.Parse()

	if *state == "" || *box == "" {
		fail("castle-tunnel needs -state and -box")
	}
	boxURL, err := url.Parse(*box)
	if err != nil || boxURL.Scheme == "" || boxURL.Host == "" {
		fail("the box address must look like https://box.example.ts.net")
	}
	if !isLoopback(*listen) {
		fail("castle-tunnel only listens on this device (127.0.0.1)")
	}

	srv := &tsnet.Server{
		Dir:      *state,
		Hostname: *name,
		// The engine's own chatter stays out of the app's pipe; the login
		// link reaches the app as a "login" event instead.
		Logf:     func(string, ...any) {},
		UserLogf: func(string, ...any) {},
	}
	defer srv.Close()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()

	if err := waitUntilJoined(ctx, srv); err != nil {
		fail(err.Error())
	}

	ln, err := net.Listen("tcp", *listen)
	if err != nil {
		fail("could not open the local door: " + err.Error())
	}
	say(map[string]string{"event": "ready", "listen": ln.Addr().String()})

	web := &http.Server{
		Handler:           newProxy(boxURL, srv.HTTPClient().Transport),
		ReadHeaderTimeout: 30 * time.Second,
	}
	go func() {
		<-ctx.Done()
		shut, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		_ = web.Shutdown(shut)
	}()
	if err := web.Serve(ln); err != nil && !errors.Is(err, http.ErrServerClosed) {
		fail("the local door closed: " + err.Error())
	}
}

// waitUntilJoined starts the engine and waits until this device is on the
// tunnel, telling the app the login link if the device is new.
func waitUntilJoined(ctx context.Context, srv *tsnet.Server) error {
	if err := srv.Start(); err != nil {
		return fmt.Errorf("the tunnel engine did not start: %w", err)
	}
	lc, err := srv.LocalClient()
	if err != nil {
		return fmt.Errorf("the tunnel engine did not start: %w", err)
	}
	watcher, err := lc.WatchIPNBus(ctx, ipn.NotifyInitialState)
	if err != nil {
		return fmt.Errorf("the tunnel engine did not start: %w", err)
	}
	defer watcher.Close()
	told := ""
	for {
		n, err := watcher.Next()
		if err != nil {
			if ctx.Err() != nil {
				return errors.New("stopped before the device joined the tunnel")
			}
			return fmt.Errorf("lost touch with the tunnel engine: %w", err)
		}
		if n.ErrMessage != nil {
			return fmt.Errorf("the tunnel engine stopped: %s", *n.ErrMessage)
		}
		if n.BrowseToURL != nil && *n.BrowseToURL != "" && *n.BrowseToURL != told {
			told = *n.BrowseToURL
			say(map[string]string{"event": "login", "url": told})
		}
		if n.State != nil && *n.State == ipn.Running {
			return nil
		}
	}
}

func isLoopback(addr string) bool {
	host, _, err := net.SplitHostPort(addr)
	if err != nil {
		return false
	}
	if strings.EqualFold(host, "localhost") {
		return true
	}
	ip := net.ParseIP(host)
	return ip != nil && ip.IsLoopback()
}
