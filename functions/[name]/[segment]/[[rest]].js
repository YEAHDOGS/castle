// Legacy deep links redirect to the castle origin. Writes never cross origins.

import { castleDoorProxy } from '../../../accounts/lib/routes.js';

export const onRequest = (context) => castleDoorProxy(context);
