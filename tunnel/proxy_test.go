package main

import (
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"testing"
)

func TestProxySendsEverythingToTheBox(t *testing.T) {
	var gotPath, gotHost, gotOrigin string
	box := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotPath, gotHost, gotOrigin = r.URL.RequestURI(), r.Host, r.Header.Get("Origin")
		io.WriteString(w, "from the box")
	}))
	defer box.Close()
	boxURL, _ := url.Parse(box.URL)

	door := httptest.NewServer(newProxy(boxURL, box.Client().Transport))
	defer door.Close()

	req, _ := http.NewRequest("GET", door.URL+"/api/files?path=%2Fmusic", nil)
	req.Header.Set("Origin", "http://tauri.localhost")
	res, err := http.DefaultClient.Do(req)
	if err != nil {
		t.Fatal(err)
	}
	body, _ := io.ReadAll(res.Body)
	res.Body.Close()

	if res.StatusCode != 200 || string(body) != "from the box" {
		t.Fatalf("got %d %q", res.StatusCode, body)
	}
	if gotPath != "/api/files?path=%2Fmusic" {
		t.Errorf("path reached the box as %q", gotPath)
	}
	if gotHost != boxURL.Host {
		t.Errorf("host reached the box as %q, want %q", gotHost, boxURL.Host)
	}
	// The box answers the app's window only if it knows the window's origin.
	if gotOrigin != "http://tauri.localhost" {
		t.Errorf("origin reached the box as %q, want the app's own", gotOrigin)
	}
}

func TestProxySaysWhenTheBoxIsAway(t *testing.T) {
	boxURL, _ := url.Parse("https://127.0.0.1:1") // nothing listens here
	door := httptest.NewServer(newProxy(boxURL, http.DefaultTransport))
	defer door.Close()

	res, err := http.Get(door.URL + "/")
	if err != nil {
		t.Fatal(err)
	}
	res.Body.Close()
	if res.StatusCode != http.StatusBadGateway {
		t.Fatalf("got %d, want 502", res.StatusCode)
	}
}

func TestOnlyListensOnThisDevice(t *testing.T) {
	for addr, want := range map[string]bool{
		"127.0.0.1:0":    true,
		"localhost:8080": true,
		"[::1]:0":        true,
		"0.0.0.0:0":      false,
		"192.168.1.5:80": false,
		":8080":          false,
	} {
		if got := isLoopback(addr); got != want {
			t.Errorf("isLoopback(%q) = %v, want %v", addr, got, want)
		}
	}
}
