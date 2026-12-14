// castle.dogs.red/new: create a castle (hardware, host your own, use this machine). See
// accounts/lib/routes.js.

import { newCastle } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => newCastle(context);
