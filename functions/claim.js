// castle.dogs.red/claim?code=<code>: the Owner links a castle to their account, for its box to
// confirm. See accounts/lib/routes.js.

import { claim } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => claim(context);
