// castle.dogs.red/u/<username>/<section> (/castles, /devices, /security).

import { userHub } from '../../../accounts/lib/routes.js';

export const onRequestGet = (context) => userHub(context);
