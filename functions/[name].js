// Account sign-in and one-time ticket to the castle origin.

import { castleHome } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => castleHome(context);
