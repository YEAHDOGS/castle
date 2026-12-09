// c.dogs.red/: Welcome to Castle, or your castles. On castle.dogs.red this falls through to
// the static landing page. See accounts/lib/routes.js.

import { home } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => home(context);
