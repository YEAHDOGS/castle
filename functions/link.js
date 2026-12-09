// castle.dogs.red/link?code=<user code>: a Castle app or a TV asks to sign in. See
// accounts/lib/routes.js.

import { link } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => link(context);
