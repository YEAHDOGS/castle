// castle.dogs.red/pair?code=<code>: a box that set itself up (the installer, or "Use this as a
// Castle" in the app) becomes the signed-in person's castle. See accounts/lib/routes.js.

import { pair } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => pair(context);
