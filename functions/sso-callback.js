// castle.dogs.red/sso-callback: where Clerk's sign-in comes back to; trades its session for
// Castle's own and goes on. See accounts/lib/routes.js.

import { ssoCallback } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => ssoCallback(context);
