// castle.dogs.red/ stays the static landing page; c.dogs.red/ 301-redirects to castle.dogs.red/.

import { home } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => home(context);
