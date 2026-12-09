// castle.dogs.red/<castle>/<rest>: catch-all door proxy through env.EDGE (Workers VPC -> box).
// Covers /<castle>/enter, /<castle>/api/v1/*, /<castle>/door.js, /<castle>/door.css, assets,
// and WebSocket upgrades while keeping /<castle> and /<castle>/invite as cloud pages.

import { castleDoorProxy } from '../../accounts/lib/routes.js';

export const onRequest = (context) => castleDoorProxy(context);
