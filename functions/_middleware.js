// Canonical host middleware: any function-routed request arriving at legacy c.dogs.red
// 301-redirects to https://castle.dogs.red with the exact same path and query.

import { canonicalMiddleware } from '../accounts/lib/routes.js';

export const onRequest = (context) => canonicalMiddleware(context);
