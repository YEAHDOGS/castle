// A self-hosted castle reached through castle.dogs.red holds no line open (each open minute
// is the free plan's time: notes/self-host.md, "Live updates"). castle.dogs.red refuses a
// live stream there with 409 and `X-Castle-Live: off`; the app then asks now and then instead.

/** A refused live stream that says to ask now and then instead. */
export const liveOff = (res) => res?.status === 409 && res.headers?.get('x-castle-live') === 'off';
