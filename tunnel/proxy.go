package main

import (
	"net/http"
	"net/http/httputil"
	"net/url"
)

// newProxy returns a handler that sends every request it gets on to the
// box, over the given transport (the private tunnel in the real helper,
// a plain one in tests). The app talks to 127.0.0.1 and never sees the
// tunnel; the box sees an ordinary HTTPS request from a device on the
// tailnet. Upgrades (WebSocket) pass through: httputil handles them.
func newProxy(box *url.URL, transport http.RoundTripper) http.Handler {
	p := &httputil.ReverseProxy{
		Rewrite: func(r *httputil.ProxyRequest) {
			r.SetURL(box)
			r.Out.Host = box.Host
			// Origin goes through untouched: the box decides which pages
			// may read its answers (the Castle app's own origins), and the
			// app's window is a different origin from this door, so without
			// it the box would send no permission and the window could read
			// nothing. Referer says nothing the box needs.
			r.Out.Header.Del("Referer")
		},
		Transport: transport,
		ErrorHandler: func(w http.ResponseWriter, _ *http.Request, err error) {
			http.Error(w, "The box is not answering through the tunnel: "+err.Error(), http.StatusBadGateway)
		},
	}
	return p
}
