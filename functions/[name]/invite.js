// castle.dogs.red/<castle>/invite?k=<key>: an invite to a castle. Only ?k= is read.

import { castleInvite } from '../../accounts/lib/routes.js';

export const onRequestGet = (context) => castleInvite(context);
