// castle.dogs.red/api/door/*: the site's JSON calls, the Castle apps' calls and the boxes' signed
// calls. Everything is in accounts/lib/api.js; accounts/README.md has the whole flow.

import { doorApi } from '../../../accounts/lib/api.js';

export const onRequest = (context) => doorApi(context);
