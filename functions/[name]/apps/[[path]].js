// Sign in on the account site and preserve an approved app path in the ticket redirect.

import { castleApp } from '../../../accounts/lib/routes.js';

export const onRequest = (context) => castleApp(context);
