// Makes the one script a browser loads as a castle's signing worker (device-worker.js): the
// device's key module (app/src/lib/device-key.js) with its `export`s taken off, then the
// worker. A service worker is loaded as a plain script here, since not every browser loads
// one as a module. Used by scripts/build-site.mjs, and by the test that checks the result.

/** A module that imports nothing, as a plain script: its `export` words taken off. */
export const plainScript = (source) => source.replace(/^export (?=(async )?function |const |let |class )/gm, '');

export function signingWorker(deviceKeySource, workerSource) {
  const script = `${plainScript(deviceKeySource)}\n${plainScript(workerSource)}`;
  if (/^(export|import)[ {]/m.test(script)) throw new Error('the signing worker must be one plain script: an import or export is left in it');
  return script;
}
