// castle.dogs.red/u/<username>: strictly private user hub (identical plain 404 for everyone else).

import { userHub } from '../../accounts/lib/routes.js';

export const onRequestGet = (context) => userHub(context);
