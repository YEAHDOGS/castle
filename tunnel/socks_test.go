package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"io"
	"net"
	"net/netip"
	"testing"
	"time"
)

// plainWay stands in for the tunnel: the ordinary network, loopback only in these tests.
type plainWay struct{}

func (plainWay) DialContext(ctx context.Context, network, address string) (net.Conn, error) {
	// Like the tunnel's own stack, this looks names up itself.
	if host, port, err := net.SplitHostPort(address); err == nil && host == "echo.test" {
		address = net.JoinHostPort("127.0.0.1", port)
	}
	var d net.Dialer
	return d.DialContext(ctx, network, address)
}

func (plainWay) LookupContextHost(ctx context.Context, host string) ([]string, error) {
	if host == "echo.test" {
		return []string{"127.0.0.1"}, nil
	}
	return net.DefaultResolver.LookupHost(ctx, host)
}

func (plainWay) ListenUDP4() (net.PacketConn, error) { return net.ListenPacket("udp4", "127.0.0.1:0") }

const testPass = "a-long-test-password"

func startDoor(t *testing.T, up bool) string {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	s := &socksServer{pass: testPass, way: func() socksNet {
		if !up {
			return nil
		}
		return plainWay{}
	}}
	go s.serve(ln)
	return ln.Addr().String()
}

// hello signs in; it answers the server's last two bytes of the sign-in.
func hello(t *testing.T, c net.Conn, user, pass string) []byte {
	t.Helper()
	if _, err := c.Write([]byte{5, 1, 2}); err != nil {
		t.Fatal(err)
	}
	choice := make([]byte, 2)
	if _, err := io.ReadFull(c, choice); err != nil || !bytes.Equal(choice, []byte{5, 2}) {
		t.Fatalf("method choice %v %v", choice, err)
	}
	msg := append([]byte{1, byte(len(user))}, user...)
	msg = append(msg, byte(len(pass)))
	msg = append(msg, pass...)
	if _, err := c.Write(msg); err != nil {
		t.Fatal(err)
	}
	got := make([]byte, 2)
	_, _ = io.ReadFull(c, got)
	return got
}

func request(t *testing.T, c net.Conn, cmd byte, host string, port uint16) []byte {
	t.Helper()
	msg := []byte{5, cmd, 0, atypDomain, byte(len(host))}
	msg = append(msg, host...)
	msg = binary.BigEndian.AppendUint16(msg, port)
	if _, err := c.Write(msg); err != nil {
		t.Fatal(err)
	}
	head := make([]byte, 10) // an IPv4 answer
	if _, err := io.ReadFull(c, head); err != nil {
		t.Fatal(err)
	}
	return head
}

func echoTCP(t *testing.T) uint16 {
	t.Helper()
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { ln.Close() })
	go func() {
		for {
			c, err := ln.Accept()
			if err != nil {
				return
			}
			go func() { defer c.Close(); _, _ = io.Copy(c, c) }()
		}
	}()
	return uint16(ln.Addr().(*net.TCPAddr).Port)
}

func TestTheDoorCarriesTCPAfterTheRightPassword(t *testing.T) {
	door := startDoor(t, true)
	port := echoTCP(t)
	c, err := net.DialTimeout("tcp", door, 2*time.Second)
	if err != nil {
		t.Fatal(err)
	}
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	if got := hello(t, c, "castle", testPass); !bytes.Equal(got, []byte{1, 0}) {
		t.Fatalf("sign-in refused: %v", got)
	}
	if head := request(t, c, cmdConnect, "echo.test", port); head[1] != repSucceeded {
		t.Fatalf("connect answered %d", head[1])
	}
	if _, err := c.Write([]byte("piece 7")); err != nil {
		t.Fatal(err)
	}
	back := make([]byte, 7)
	if _, err := io.ReadFull(c, back); err != nil || string(back) != "piece 7" {
		t.Fatalf("echo %q %v", back, err)
	}
}

func TestAWrongPasswordOrNoPasswordGetsNothing(t *testing.T) {
	door := startDoor(t, true)
	c, _ := net.Dial("tcp", door)
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	if got := hello(t, c, "castle", "not the password"); !bytes.Equal(got, []byte{1, 1}) {
		t.Fatalf("a wrong password was answered %v", got)
	}
	// Offering only "no authentication" is refused outright.
	c2, _ := net.Dial("tcp", door)
	defer c2.Close()
	_ = c2.SetDeadline(time.Now().Add(5 * time.Second))
	_, _ = c2.Write([]byte{5, 1, 0})
	choice := make([]byte, 2)
	_, _ = io.ReadFull(c2, choice)
	if !bytes.Equal(choice, []byte{5, 0xff}) {
		t.Fatalf("no-auth was answered %v", choice)
	}
}

func TestWithTheTunnelDownNothingGoesOut(t *testing.T) {
	door := startDoor(t, false)
	port := echoTCP(t)
	c, _ := net.Dial("tcp", door)
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	hello(t, c, "castle", testPass)
	if head := request(t, c, cmdConnect, "echo.test", port); head[1] != repUnreachable {
		t.Fatalf("with the tunnel down, connect answered %d", head[1])
	}
}

func TestUDPGoesOutAndComesBackWrapped(t *testing.T) {
	door := startDoor(t, true)
	far, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer far.Close()
	go func() {
		buf := make([]byte, 2048)
		for {
			n, from, err := far.ReadFrom(buf)
			if err != nil {
				return
			}
			_, _ = far.WriteTo(append([]byte("re:"), buf[:n]...), from)
		}
	}()
	farPort := uint16(far.LocalAddr().(*net.UDPAddr).Port)

	c, _ := net.Dial("tcp", door)
	defer c.Close()
	_ = c.SetDeadline(time.Now().Add(5 * time.Second))
	hello(t, c, "castle", testPass)
	head := request(t, c, cmdUDPAssociate, "0.0.0.0", 0)
	if head[1] != repSucceeded {
		t.Fatalf("associate answered %d", head[1])
	}
	relay := netip.AddrPortFrom(netip.AddrFrom4([4]byte(head[4:8])), binary.BigEndian.Uint16(head[8:10]))
	me, _ := net.ListenPacket("udp4", "127.0.0.1:0")
	defer me.Close()
	_ = me.SetDeadline(time.Now().Add(5 * time.Second))
	// RSV RSV FRAG, then a name the tunnel looks up, then the port and the data.
	dgram := []byte{0, 0, 0, atypDomain, byte(len("echo.test"))}
	dgram = append(dgram, "echo.test"...)
	dgram = binary.BigEndian.AppendUint16(dgram, farPort)
	dgram = append(dgram, "dht ping"...)
	if _, err := me.WriteTo(dgram, net.UDPAddrFromAddrPort(relay)); err != nil {
		t.Fatal(err)
	}
	buf := make([]byte, 2048)
	n, _, err := me.ReadFrom(buf)
	if err != nil {
		t.Fatal(err)
	}
	got := buf[:n]
	if got[3] != atypIPv4 || binary.BigEndian.Uint16(got[8:10]) != farPort || string(got[10:]) != "re:dht ping" {
		t.Fatalf("came back as %v", got)
	}
	// Closing the TCP connection ends the association.
	c.Close()
	time.Sleep(200 * time.Millisecond)
	_, _ = me.WriteTo(dgram, net.UDPAddrFromAddrPort(relay))
	_ = me.SetDeadline(time.Now().Add(500 * time.Millisecond))
	if _, _, err := me.ReadFrom(buf); err == nil {
		t.Fatal("the association outlived its connection")
	}
}
