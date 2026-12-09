// castle.dogs.red/<castle>/<segment>[/<rest>]: catch-all door proxy through env.EDGE (Workers VPC -> box).
// Uses [segment]/[[rest]] instead of [[path]] so Cloudflare Pages' path-to-regexp router
// never matches single-segment static routes like /account, /link, /claim, /sso-callback, or /d.

import { castleDoorProxy } from '../../../accounts/lib/routes.js';

export const onRequest = (context) => castleDoorProxy(context);
