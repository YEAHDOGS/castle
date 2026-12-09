// c.dogs.red/<castle>/invite?k=<key>: an invite to a castle. See accounts/lib/routes.js.

import { castleInvite } from '../../accounts/lib/routes.js';

export const onRequestGet = (context) => castleInvite(context);
