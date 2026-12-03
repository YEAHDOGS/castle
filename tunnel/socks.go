package main

// A SOCKS5 door into the Mullvad tunnel, for one program on the box that cannot ask
// fetch.sock: the torrent client (qbittorrent-nox, as the castle-torrent account).
//
//	castle-tunnel mullvad ... -socks 127.0.0.1:9050 -socks-key FILE
//
// What it does and does not do:
//
//   - Everything it carries goes through the tunnel's own network stack. When the tunnel is
//     down it refuses (SOCKS "network unreachable"); there is no way out of it over the home
//     connection, because it has none: it only ever dials through netstack.
//   - Names are looked up inside the tunnel too (Mullvad's resolver), so a tracker's name is
//     never asked of the home network.
//   - CONNECT (TCP) and UDP ASSOCIATE (DHT, uTP, UDP trackers) over IPv4; UDP to IPv6 is
//     dropped. BIND (incoming connections) is refused: Mullvad forwards no ports.
//   - It asks for a name and password (RFC 1929): the name "castle" and the contents of the
//     -socks-key file, which only this account and the torrent account can read. It listens
//     on loopback only; the box's egress firewall keeps the torrent account from reaching
//     anything else (os/tools/castle/box/castle-egress.nft).

import (
	"context"
	"crypto/subtle"
	"encoding/binary"
	"errors"
	"io"
	"net"
	"net/netip"
	"strconv"
	"sync"
	"time"
)

const (
	socksVersion    = 5
	socksUser       = "castle"
	socksDialWait   = 30 * time.Second
	socksHelloWait  = 20 * time.Second
	socksUDPMax     = 64 * 1024
	socksUDPIdle    = 10 * time.Minute
	repSucceeded    = 0x00
	repFailure      = 0x01
	repUnreachable  = 0x03
	repHostUnreach  = 0x04
	repCmdNotSupp   = 0x07
	repAddrNotSupp  = 0x08
	atypIPv4        = 0x01
	atypDomain      = 0x03
	atypIPv6        = 0x04
	cmdConnect      = 0x01
	cmdUDPAssociate = 0x03
)

// socksNet is the way out: the tunnel in the real helper, the plain network in tests.
type socksNet interface {
	DialContext(ctx context.Context, network, address string) (net.Conn, error)
	LookupContextHost(ctx context.Context, host string) ([]string, error)
	ListenUDP4() (net.PacketConn, error)
}

type socksServer struct {
	pass string
	// The tunnel right now; nil while it is down.
	way func() socksNet
}

func (s *socksServer) serve(ln net.Listener) {
	for {
		c, err := ln.Accept()
		if err != nil {
			return
		}
		go func() {
			defer c.Close()
			s.handle(c)
		}()
	}
}

func (s *socksServer) handle(c net.Conn) {
	_ = c.SetDeadline(time.Now().Add(socksHelloWait))
	if !s.greet(c) {
		return
	}
	cmd, host, port, err := readAddrRequest(c)
	if err != nil {
		var code byte = repFailure
		if errors.Is(err, errAddrType) {
			code = repAddrNotSupp
		}
		_ = reply(c, code, nil)
		return
	}
	way := s.way()
	if way == nil {
		_ = reply(c, repUnreachable, nil)
		return
	}
	switch cmd {
	case cmdConnect:
		s.connect(c, way, host, port)
	case cmdUDPAssociate:
		s.associate(c, way)
	default:
		_ = reply(c, repCmdNotSupp, nil)
	}
}

// greet takes the method choice and the name and password. Only name and password is offered.
func (s *socksServer) greet(c net.Conn) bool {
	head := make([]byte, 2)
	if _, err := io.ReadFull(c, head); err != nil || head[0] != socksVersion {
		return false
	}
	methods := make([]byte, head[1])
	if _, err := io.ReadFull(c, methods); err != nil {
		return false
	}
	offered := false
	for _, m := range methods {
		offered = offered || m == 0x02
	}
	if !offered {
		_, _ = c.Write([]byte{socksVersion, 0xff})
		return false
	}
	if _, err := c.Write([]byte{socksVersion, 0x02}); err != nil {
		return false
	}
	// RFC 1929: VER(1) ULEN NAME PLEN PASS.
	ver := make([]byte, 2)
	if _, err := io.ReadFull(c, ver); err != nil || ver[0] != 0x01 {
		return false
	}
	name := make([]byte, ver[1])
	if _, err := io.ReadFull(c, name); err != nil {
		return false
	}
	plen := make([]byte, 1)
	if _, err := io.ReadFull(c, plen); err != nil {
		return false
	}
	pass := make([]byte, plen[0])
	if _, err := io.ReadFull(c, pass); err != nil {
		return false
	}
	ok := s.pass != "" &&
		subtle.ConstantTimeCompare(name, []byte(socksUser)) == 1 &&
		subtle.ConstantTimeCompare(pass, []byte(s.pass)) == 1
	if !ok {
		_, _ = c.Write([]byte{0x01, 0x01})
		return false
	}
	_, err := c.Write([]byte{0x01, 0x00})
	return err == nil
}

var errAddrType = errors.New("address type not supported")

// readAddrRequest reads VER CMD RSV ATYP ADDR PORT.
func readAddrRequest(r io.Reader) (cmd byte, host string, port uint16, err error) {
	head := make([]byte, 3)
	if _, err = io.ReadFull(r, head); err != nil {
		return
	}
	if head[0] != socksVersion {
		err = errors.New("not SOCKS5")
		return
	}
	cmd = head[1]
	host, port, err = readAddr(r)
	return
}

func readAddr(r io.Reader) (string, uint16, error) {
	atyp := make([]byte, 1)
	if _, err := io.ReadFull(r, atyp); err != nil {
		return "", 0, err
	}
	var host string
	switch atyp[0] {
	case atypIPv4:
		b := make([]byte, 4)
		if _, err := io.ReadFull(r, b); err != nil {
			return "", 0, err
		}
		host = netip.AddrFrom4([4]byte(b)).String()
	case atypIPv6:
		b := make([]byte, 16)
		if _, err := io.ReadFull(r, b); err != nil {
			return "", 0, err
		}
		host = netip.AddrFrom16([16]byte(b)).String()
	case atypDomain:
		n := make([]byte, 1)
		if _, err := io.ReadFull(r, n); err != nil {
			return "", 0, err
		}
		b := make([]byte, n[0])
		if _, err := io.ReadFull(r, b); err != nil {
			return "", 0, err
		}
		host = string(b)
	default:
		return "", 0, errAddrType
	}
	p := make([]byte, 2)
	if _, err := io.ReadFull(r, p); err != nil {
		return "", 0, err
	}
	return host, binary.BigEndian.Uint16(p), nil
}

// encodeAddr is ATYP ADDR PORT for an address the tunnel gave.
func encodeAddr(ap netip.AddrPort) []byte {
	var out []byte
	a := ap.Addr().Unmap()
	if a.Is4() {
		b := a.As4()
		out = append([]byte{atypIPv4}, b[:]...)
	} else {
		b := a.As16()
		out = append([]byte{atypIPv6}, b[:]...)
	}
	return binary.BigEndian.AppendUint16(out, ap.Port())
}

func reply(c net.Conn, code byte, bound *netip.AddrPort) error {
	addr := netip.AddrPortFrom(netip.IPv4Unspecified(), 0)
	if bound != nil {
		addr = *bound
	}
	_, err := c.Write(append([]byte{socksVersion, code, 0x00}, encodeAddr(addr)...))
	return err
}

func (s *socksServer) connect(c net.Conn, way socksNet, host string, port uint16) {
	ctx, cancel := context.WithTimeout(context.Background(), socksDialWait)
	out, err := way.DialContext(ctx, "tcp", net.JoinHostPort(host, strconv.Itoa(int(port))))
	cancel()
	if err != nil {
		_ = reply(c, repHostUnreach, nil)
		return
	}
	defer out.Close()
	if reply(c, repSucceeded, nil) != nil {
		return
	}
	_ = c.SetDeadline(time.Time{})
	done := make(chan struct{}, 2)
	go func() {
		_, _ = io.Copy(out, c)
		closeWrite(out)
		done <- struct{}{}
	}()
	go func() {
		_, _ = io.Copy(c, out)
		closeWrite(c)
		done <- struct{}{}
	}()
	<-done
	<-done
}

func closeWrite(c net.Conn) {
	if cw, ok := c.(interface{ CloseWrite() error }); ok {
		_ = cw.CloseWrite()
	} else {
		_ = c.Close()
	}
}

// associate relays datagrams between the program (on loopback) and the tunnel until the
// program closes the TCP connection it asked on, or nothing moves for socksUDPIdle.
func (s *socksServer) associate(c net.Conn, way socksNet) {
	local, err := net.ListenPacket("udp4", "127.0.0.1:0")
	if err != nil {
		_ = reply(c, repFailure, nil)
		return
	}
	defer local.Close()
	far, err := way.ListenUDP4()
	if err != nil {
		_ = reply(c, repUnreachable, nil)
		return
	}
	defer far.Close()
	bound := local.LocalAddr().(*net.UDPAddr).AddrPort()
	if reply(c, repSucceeded, &bound) != nil {
		return
	}
	_ = c.SetDeadline(time.Time{})

	var (
		mu     sync.Mutex
		client netip.AddrPort // where the program sends from: the first datagram decides
		names  = map[string]netip.Addr{}
	)
	stop := make(chan struct{})
	var once sync.Once
	end := func() { once.Do(func() { close(stop); _ = local.Close(); _ = far.Close() }) }
	defer end()
	// The association lives as long as the TCP connection.
	go func() {
		_, _ = io.Copy(io.Discard, c)
		end()
	}()
	// From the program, out through the tunnel.
	go func() {
		buf := make([]byte, socksUDPMax)
		for {
			_ = local.SetReadDeadline(time.Now().Add(socksUDPIdle))
			n, from, err := local.ReadFrom(buf)
			if err != nil {
				end()
				return
			}
			src := from.(*net.UDPAddr).AddrPort()
			if !src.Addr().Unmap().IsLoopback() {
				continue
			}
			mu.Lock()
			if !client.IsValid() {
				client = src
			}
			same := client == src
			mu.Unlock()
			if !same {
				continue
			}
			dst, payload, ok := s.unwrap(buf[:n], way, names)
			if !ok {
				continue
			}
			_, _ = far.WriteTo(payload, net.UDPAddrFromAddrPort(dst))
		}
	}()
	// From the tunnel, back to the program.
	go func() {
		buf := make([]byte, socksUDPMax)
		for {
			n, from, err := far.ReadFrom(buf)
			if err != nil {
				end()
				return
			}
			ua, ok := from.(*net.UDPAddr)
			if !ok {
				continue
			}
			mu.Lock()
			to := client
			mu.Unlock()
			if !to.IsValid() {
				continue
			}
			packet := append([]byte{0, 0, 0}, encodeAddr(ua.AddrPort())...)
			packet = append(packet, buf[:n]...)
			_, _ = local.WriteTo(packet, net.UDPAddrFromAddrPort(to))
		}
	}()
	<-stop
}

// unwrap reads RSV(2) FRAG(1) ATYP ADDR PORT DATA. Fragments are not taken; a name is
// looked up in the tunnel once and remembered for the association.
func (s *socksServer) unwrap(b []byte, way socksNet, names map[string]netip.Addr) (netip.AddrPort, []byte, bool) {
	if len(b) < 4 || b[2] != 0 {
		return netip.AddrPort{}, nil, false
	}
	r := &countingReader{b: b[3:]}
	host, port, err := readAddr(r)
	if err != nil {
		return netip.AddrPort{}, nil, false
	}
	payload := b[3+r.n:]
	addr, err := netip.ParseAddr(host)
	if err != nil {
		cached, seen := names[host]
		if !seen {
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
			found, lerr := way.LookupContextHost(ctx, host)
			cancel()
			if lerr != nil {
				return netip.AddrPort{}, nil, false
			}
			for _, f := range found {
				if a, perr := netip.ParseAddr(f); perr == nil && a.Unmap().Is4() {
					cached = a.Unmap()
					break
				}
			}
			if len(names) > 4096 {
				clear(names)
			}
			names[host] = cached
		}
		addr = cached
	}
	addr = addr.Unmap()
	if !addr.Is4() {
		return netip.AddrPort{}, nil, false
	}
	return netip.AddrPortFrom(addr, port), payload, true
}

type countingReader struct {
	b []byte
	n int
}

func (r *countingReader) Read(p []byte) (int, error) {
	if r.n >= len(r.b) {
		return 0, io.EOF
	}
	k := copy(p, r.b[r.n:])
	r.n += k
	return k, nil
}
