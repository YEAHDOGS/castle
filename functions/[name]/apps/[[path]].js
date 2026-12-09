// c.dogs.red/<castle>/apps/<app>/...: a program on the castle's box, opened through its
// public door with a ticket once the person is signed in and let in. See accounts/lib/routes.js
// and accounts/lib/apppath.js.

import { castleApp } from '../../../accounts/lib/routes.js';

export const onRequestGet = (context) => castleApp(context);
