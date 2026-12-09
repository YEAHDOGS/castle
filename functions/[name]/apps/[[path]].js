// castle.dogs.red/<castle>/apps/<app>/*: direct GET links without __Secure-castle go through
// the cloud ticket hand-off; requests carrying __Secure-castle, Bearer auth, non-GET methods,
// or WebSocket upgrades proxy directly through env.EDGE to the box's door.

import { castleApp } from '../../../accounts/lib/routes.js';

export const onRequest = (context) => castleApp(context);
