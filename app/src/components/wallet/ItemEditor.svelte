<!-- ItemEditor: add or change a card, a login, a key or a note. Secrets already kept are never
     loaded into the form: their boxes start empty, and are sent only when something is typed
     (or "Remove" is pressed), so editing a card's name does not bring its number to the screen. -->
<script>
  import { Eye, EyeOff, Wand2, Check, TriangleAlert } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { luhn, groupsOfFour, guessNetwork, digitsOf, cleanExpiry, generatePassword, NETWORKS } from '../../lib/wallet.js';
  import Sheet from './Sheet.svelte';
  import { INPUT, AREA, LABEL, BTN, BTN_PRIMARY, KEY_KINDS } from './ui.js';

  /** item: the item's details (walletItem) to change one, or null for a new `kind`. */
  let { source, item = null, kind = 'card', onsaved, onclose } = $props();

  const COLOURS = ['#1e3a8a', '#7c2d12', '#065f46', '#581c87', '#831843', '#334155', '#713f12', '#0e7490'];
  const TITLES = { card: 'card', login: 'login', key: 'key', note: 'note' };
  const SECRETS = { card: ['number', 'cvc'], login: ['password', 'totp'], key: ['secret'], note: ['text'] };

  // The form starts from the item as it was when the editor opened; it does not follow later changes.
  const start = () => ({
    kind: item?.kind || kind,
    label: item?.label || '',
    colour: item?.colour || COLOURS[0],
    notes: item?.notes || '',
    nameOnCard: item?.nameOnCard || '',
    last4: item?.last4 || '',
    expiry: item?.expiry || '',
    postcode: item?.postcode || '',
    network: item?.network || '',
    site: item?.site || '',
    address: item?.address || '',
    username: item?.username || '',
    keyKind: item?.keyKind || 'api',
  });
  const { kind: k, ...initial } = start();
  let form = $state(initial);
  // What was typed into each secret box; '' with `cleared` set means remove it.
  let secret = $state({ number: '', cvc: '', password: '', totp: '', secret: '', text: '' });
  let cleared = $state({});
  let showPassword = $state(false);
  let saving = $state(false);
  let error = $state('');
  let gen = $state({ length: 20, lower: true, upper: true, digits: true, symbols: true });

  const has = (field) => !!item?.has?.[field] && !cleared[field];
  const numberDigits = $derived(digitsOf(secret.number));
  const numberOk = $derived(numberDigits.length === 0 ? null : luhn(numberDigits));

  function typeNumber(e) {
    const digits = digitsOf(e.currentTarget.value).slice(0, 19);
    secret.number = groupsOfFour(digits);
    e.currentTarget.value = secret.number;
    if (digits.length >= 4) form.last4 = digits.slice(-4);
    const guessed = guessNetwork(digits);
    if (guessed) form.network = guessed;
  }

  function makePassword() {
    secret.password = generatePassword(gen);
    showPassword = true;
  }

  async function save(e) {
    e.preventDefault();
    if (saving) return;
    error = '';
    if (!form.label.trim()) return (error = k === 'login' ? 'Give it a name, like the site.' : 'Give it a name.');
    if (k === 'card') {
      if (numberDigits && !numberOk) return (error = 'That card number does not pass the check. Look for a mistyped digit.');
      if (form.expiry && !cleanExpiry(form.expiry)) return (error = 'Write the expiry as month and year, like 07/29.');
      if (form.last4 && !/^\d{4}$/.test(form.last4)) return (error = 'The last four are four digits.');
    }
    const body = { id: item?.id, kind: k, ...form, expiry: cleanExpiry(form.expiry) || form.expiry };
    for (const field of SECRETS[k]) {
      if (cleared[field] && !secret[field]) body[field] = '';
      else if (secret[field]) body[field] = field === 'number' ? numberDigits : secret[field];
      else body[field] = null; // keep what is kept
    }
    saving = true;
    try {
      const saved = await source.walletSave(body);
      store.toast(item ? 'Saved' : 'Added to your wallet');
      onsaved?.(saved);
    } catch (err) {
      error = err?.message || 'That could not be saved';
    }
    saving = false;
  }
</script>

{#snippet keptHint(field)}
  {#if has(field)}
    <span class="mt-1 flex items-center gap-2 text-[12px] text-text-faint">
      Kept. Type to replace it.
      <button type="button" class="text-bridge underline" onclick={() => ((cleared[field] = true), (secret[field] = ''))}>Remove</button>
    </span>
  {:else if cleared[field]}
    <span class="mt-1 block text-[12px] text-chiral">Removed when you save.</span>
  {/if}
{/snippet}

<Sheet title={item ? `Change ${item.label}` : `New ${TITLES[k]}`} {onclose}>
  <form class="space-y-4" onsubmit={save}>
    <label class="block">
      <span class={LABEL}>{k === 'login' ? 'NAME OR SITE' : 'NAME'}</span>
      <input class={INPUT} bind:value={form.label} maxlength="120" autocomplete="off" placeholder={k === 'card' ? 'Everyday card' : k === 'login' ? 'Example Bank' : k === 'key' ? 'Payments API key' : 'Locker code'} />
    </label>

    {#if k === 'card'}
      <p class="border border-hairline bg-white/[0.02] p-3 text-[12px] leading-relaxed text-text-dim">
        The full number and security code are optional. The last four digits and the expiry are enough to tell your cards apart and to be warned before one runs out.
      </p>
      <label class="block">
        <span class={LABEL}>CARD NUMBER (OPTIONAL)</span>
        <input class="{INPUT} font-mono" value={secret.number} oninput={typeNumber} inputmode="numeric" autocomplete="off" spellcheck="false" placeholder={has('number') ? '•••• •••• •••• ' + (item?.last4 || '') : '4111 1111 1111 1111'} />
        {#if numberOk === true}
          <span class="mt-1 flex items-center gap-1 text-[12px] text-live"><Check class="h-3.5 w-3.5" /> Passes the check{form.network ? ` · ${NETWORKS[form.network]}` : ''}</span>
        {:else if numberOk === false && numberDigits.length >= 12}
          <span class="mt-1 flex items-center gap-1 text-[12px] text-chiral"><TriangleAlert class="h-3.5 w-3.5" /> Does not pass the check yet</span>
        {/if}
        {@render keptHint('number')}
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>LAST FOUR</span>
          <input class="{INPUT} font-mono" bind:value={form.last4} maxlength="4" inputmode="numeric" autocomplete="off" placeholder="1111" />
        </label>
        <label class="block">
          <span class={LABEL}>EXPIRES</span>
          <input class="{INPUT} font-mono" bind:value={form.expiry} maxlength="7" inputmode="numeric" autocomplete="off" placeholder="MM/YY" />
        </label>
        <label class="block">
          <span class={LABEL}>SECURITY CODE (OPTIONAL)</span>
          <input class="{INPUT} font-mono" type="password" bind:value={secret.cvc} maxlength="4" inputmode="numeric" autocomplete="off" placeholder={has('cvc') ? '•••' : ''} />
          {@render keptHint('cvc')}
        </label>
        <label class="block">
          <span class={LABEL}>NETWORK</span>
          <select class={INPUT} bind:value={form.network}>
            {#each Object.entries(NETWORKS) as [id, word] (id)}<option value={id}>{id ? word : 'Not sure'}</option>{/each}
          </select>
        </label>
      </div>
      <label class="block">
        <span class={LABEL}>NAME ON CARD</span>
        <input class={INPUT} bind:value={form.nameOnCard} maxlength="80" autocomplete="off" />
      </label>
      <label class="block">
        <span class={LABEL}>BILLING POSTCODE</span>
        <input class={INPUT} bind:value={form.postcode} maxlength="12" autocomplete="off" />
      </label>
      <div>
        <span class={LABEL}>COLOUR</span>
        <div class="flex flex-wrap gap-2">
          {#each COLOURS as colour (colour)}
            <button type="button" class="h-8 w-8 rounded-full ring-2 {form.colour === colour ? 'ring-white' : 'ring-transparent'}" style="background: {colour}" onclick={() => (form.colour = colour)} aria-label={`Colour ${colour}`}></button>
          {/each}
        </div>
      </div>
    {:else if k === 'login'}
      <label class="block">
        <span class={LABEL}>ADDRESS</span>
        <input class={INPUT} bind:value={form.address} maxlength="500" autocomplete="off" inputmode="url" placeholder="https://" />
      </label>
      <label class="block">
        <span class={LABEL}>USERNAME OR EMAIL</span>
        <input class={INPUT} bind:value={form.username} maxlength="200" autocomplete="off" spellcheck="false" />
      </label>
      <label class="block">
        <span class={LABEL}>PASSWORD</span>
        <span class="flex gap-2">
          <input class="{INPUT} font-mono" type={showPassword ? 'text' : 'password'} bind:value={secret.password} maxlength="500" autocomplete="new-password" spellcheck="false" placeholder={has('password') ? '••••••••' : ''} />
          <button type="button" class={BTN + ' h-11'} onclick={() => (showPassword = !showPassword)} aria-label={showPassword ? 'Hide password' : 'Show password'}>
            {#if showPassword}<EyeOff class="h-4 w-4" />{:else}<Eye class="h-4 w-4" />{/if}
          </button>
        </span>
        {@render keptHint('password')}
      </label>
      <div class="border border-hairline p-3">
        <div class="flex flex-wrap items-center gap-3">
          <span class="micro text-text-faint">MAKE ONE</span>
          <label class="flex min-w-0 flex-1 items-center gap-2 text-[13px] text-text-dim">
            <input type="range" min="8" max="64" bind:value={gen.length} class="min-w-0 flex-1 accent-[var(--color-chiral)]" aria-label="Length" />
            <span class="w-6 tabular-nums text-white">{gen.length}</span>
          </label>
        </div>
        <div class="mt-2 flex flex-wrap gap-x-4 gap-y-2 text-[13px] text-text-dim">
          <label class="flex items-center gap-1.5"><input type="checkbox" bind:checked={gen.lower} /> abc</label>
          <label class="flex items-center gap-1.5"><input type="checkbox" bind:checked={gen.upper} /> ABC</label>
          <label class="flex items-center gap-1.5"><input type="checkbox" bind:checked={gen.digits} /> 123</label>
          <label class="flex items-center gap-1.5"><input type="checkbox" bind:checked={gen.symbols} /> #$%</label>
          <button type="button" class={BTN + ' ml-auto'} onclick={makePassword}><Wand2 class="h-3.5 w-3.5" /> MAKE</button>
        </div>
        <p class="mt-2 text-[11px] text-text-faint">Made on this device with its secure random. Look-alike letters are left out.</p>
      </div>
      <label class="block">
        <span class={LABEL}>AUTHENTICATOR SECRET (OPTIONAL)</span>
        <input class="{INPUT} font-mono" type="password" bind:value={secret.totp} maxlength="1000" autocomplete="off" spellcheck="false" placeholder={has('totp') ? '••••••••' : 'JBSW Y3DP EHPK 3PXP'} />
        <span class="mt-1 block text-[12px] leading-relaxed text-text-faint">When a site sets up two-step sign-in, it shows a QR code and a line of letters under it ("can't scan?"). Paste those letters, or the otpauth:// link, and the wallet shows the six-digit code an authenticator app would.</span>
        {@render keptHint('totp')}
      </label>
    {:else if k === 'key'}
      <label class="block">
        <span class={LABEL}>WHAT KIND</span>
        <select class={INPUT} bind:value={form.keyKind}>
          {#each KEY_KINDS as [id, word] (id)}<option value={id}>{word}</option>{/each}
        </select>
      </label>
      <label class="block">
        <span class={LABEL}>THE KEY ITSELF</span>
        <textarea class="{AREA} font-mono" rows="6" bind:value={secret.secret} maxlength="16000" autocomplete="off" spellcheck="false" placeholder={has('secret') ? 'Kept. Type to replace it.' : 'Paste it here. Many lines are fine.'}></textarea>
        {@render keptHint('secret')}
      </label>
    {:else}
      <label class="block">
        <span class={LABEL}>NOTE (KEPT HIDDEN LIKE A SECRET)</span>
        <textarea class={AREA} rows="6" bind:value={secret.text} maxlength="16000" autocomplete="off" placeholder={has('text') ? 'Kept. Type to replace it.' : ''}></textarea>
        {@render keptHint('text')}
      </label>
    {/if}

    {#if k !== 'note'}
      <label class="block">
        <span class={LABEL}>NOTES</span>
        <textarea class={AREA} rows="3" bind:value={form.notes} maxlength="4000"></textarea>
      </label>
    {/if}

    {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
    <div class="flex justify-end gap-2">
      <button type="button" class={BTN + ' h-11'} onclick={onclose}>CANCEL</button>
      <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE'}</button>
    </div>
  </form>
</Sheet>
