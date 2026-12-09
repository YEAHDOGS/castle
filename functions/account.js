// castle.dogs.red/account: Welcome to Castle when signed out, 302 to /u/<handle> when signed in.

import { account } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => account(context);
