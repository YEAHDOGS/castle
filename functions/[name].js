// castle.dogs.red/<castle>: approved members receive a ticket redirect to /<castle>/enter,
// browsers on /<castle>/ with __Secure-castle proxy to the box via env.EDGE, and everyone else
// sees the castle's base page. Unknown names fall through to the static site.

import { castleHome } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => castleHome(context);
