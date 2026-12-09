// c.dogs.red/<castle> (castle.dogs.red/<castle> moves there): straight in for an approved
// member, otherwise the castle's own base page. A name that is not a castle falls through to
// the static site. See accounts/lib/routes.js.

import { castleHome } from '../accounts/lib/routes.js';

export const onRequestGet = (context) => castleHome(context);
