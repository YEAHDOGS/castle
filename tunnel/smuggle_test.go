package main

import (
	"bufio"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"sync"
	"testing"
	"time"
)

// Security gate 9: request smuggling. The door reads each request in full
// and writes a fresh one to the box, so whatever framing tricks a client
// sends, the box sees exactly the requests the door saw, never one hidden
// in another's body. Framing the door cannot read for sure is refused.
func TestHiddenRequestsNeverReachTheBox(t *testing.T) {
	var mu sync.Mutex
	var atDoor, atBox []string
	box := httptest.NewTLSServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		io.Copy(io.Discard, r.Body)
		mu.Lock()
		atBox = append(atBox, r.Method+" "+r.URL.Path)
		mu.Unlock()
		io.WriteString(w, "ok")
	}))
	defer box.Close()
	boxURL, _ := url.Parse(box.URL)
	proxy := newProxy(boxURL, box.Client().Transport)
	door := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		atDoor = append(atDoor, r.Method+" "+r.URL.Path)
		mu.Unlock()
		proxy.ServeHTTP(w, r)
	}))
	defer door.Close()

	hidden := "GET /smuggled HTTP/1.1\r\nHost: x\r\n\r\n"
	refused := []struct{ name, raw string }{
		{"two different lengths", "POST /a HTTP/1.1\r\nHost: x\r\nContent-Length: 4\r\nContent-Length: 40\r\n\r\nabcd" + hidden},
		{"an unknown transfer coding", "POST /a HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: xchunked\r\nContent-Length: 4\r\n\r\nabcd" + hidden},
		{"chunked not last", "POST /a HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked, identity\r\n\r\n0\r\n\r\n" + hidden},
		{"a length with a sign", "POST /a HTTP/1.1\r\nHost: x\r\nContent-Length: +4\r\n\r\nabcd" + hidden},
		{"a bare line feed in a header name", "POST /a HTTP/1.1\r\nHost: x\r\nTransfer-Encoding\n: chunked\r\nContent-Length: 4\r\n\r\nabcd" + hidden},
	}
	for _, c := range refused {
		statuses := send(t, door.Listener.Addr().String(), c.raw)
		if len(statuses) == 0 || statuses[0] < 400 {
			t.Errorf("%s: answered %v, want a refusal", c.name, statuses)
		}
	}

	// Both a length and chunked: the door goes by chunked (and drops the
	// length), so what follows the last chunk is a second request of the
	// same client's, which the box sees only because the door did too.
	send(t, door.Listener.Addr().String(), "POST /b HTTP/1.1\r\nHost: x\r\nContent-Length: 40\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabcd\r\n0\r\n\r\n"+hidden)

	mu.Lock()
	defer mu.Unlock()
	for _, seen := range atBox {
		if seen == "GET /smuggled" && !contains(atDoor, seen) {
			t.Errorf("the box saw a request the door never did: %v (door %v)", atBox, atDoor)
		}
		if strings.HasSuffix(seen, " /a") {
			t.Errorf("a refused request reached the box: %v", atBox)
		}
	}
	if strings.Join(atBox, ",") != "POST /b,GET /smuggled" {
		t.Errorf("the box saw %v, want the chunked request and the one after it", atBox)
	}
	if strings.Join(atBox, ",") != strings.Join(atDoor, ",") {
		t.Errorf("the box saw %v, the door %v: they must agree", atBox, atDoor)
	}
}

// send writes raw bytes on one connection and reads every answer that comes
// back until the door goes quiet, returning their status codes in order.
func send(t *testing.T, addr, raw string) []int {
	t.Helper()
	conn, err := net.Dial("tcp", addr)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	if _, err := io.WriteString(conn, raw); err != nil {
		t.Fatal(err)
	}
	conn.SetReadDeadline(time.Now().Add(2 * time.Second))
	reader := bufio.NewReader(conn)
	var statuses []int
	for {
		res, err := http.ReadResponse(reader, nil)
		if err != nil {
			return statuses
		}
		io.Copy(io.Discard, res.Body)
		res.Body.Close()
		statuses = append(statuses, res.StatusCode)
		if res.Close {
			return statuses
		}
	}
}

func contains(list []string, s string) bool {
	for _, x := range list {
		if x == s {
			return true
		}
	}
	return false
}
