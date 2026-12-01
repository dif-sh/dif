# @dif.sh/sdk

Client SDK for [dif.sh](https://dif.sh). Handles two things:

1. **Experiment assignment**: picks the variant for each user and fires a
   deterministic exposure event.
2. **Metric tracking**: fires conversion and outcome events so the analysis
   layer can compute lift.

## Install

```sh
npm install @dif.sh/sdk
```

Zero runtime dependencies. Works in the browser and on the server
(Node 20.6+).

## Initialize once, at app boot

```ts
import "../dif/generated/client"; // side effect: registers active experiments
import { attributes } from "../dif/generated/audiences";
import { events } from "../dif/generated/events"; // cloud config + publishable key
import { dif } from "@dif.sh/sdk";

dif.init({
  events,                          // from `dif build`; carries your publishable key
  userId: () => currentUser?.id ?? null,
  attributes: () => attributes(),  // wired audience bag from `dif build`
});
```

Connect the project once with the key from dif analytics onboarding —
`dif connect --key dif_pk_live_…` (or `dif init --key …` on a new project). That writes the
key into `dif/config.yaml`, and `dif build` bakes it into
`dif/generated/events.ts`, so nothing secret is pasted into app code and no env
var is needed. Get the key from your project's Settings → Keys tab in dif
analytics; publishable keys are safe to embed in browser bundles (they can only
write to `/v1/track` and `/v1/exposure`, and are scoped by origin allowlist).
Page views use the [tracking script](#tracking-script) with a site key
(`dif_site_…`). Never pass a site key to `dif.init`.

Known limit: today the SDK cannot send page views, `anonymous: true` tracks or
`identify` traits with a project key. Those go to `/v1/batch`, which accepts
only site keys. A backend fix is planned. On a marketing site with visitors who
are not signed in, use the tracking script's `window.dif.track()`.
Secret keys (`dif_live_…`, `dif_test_…`) are for servers only. They go in
the `Authorization` header, and `/v1/batch` refuses one in the URL.

Passing an explicit top-level `publishableKey` to `dif.init` still works and
overrides the one baked into `events` — handy for per-environment keys.

## Anonymous visitors

An experiment needs a user id to bucket a visitor. With no id, `dif()`
shows control and sends no exposure. Outside production, the SDK warns
once in the console when this happens.

For visitors who are not signed in, such as on a marketing site, set
`anonymousUserId: true`:

```ts
dif.init({
  events,
  userId: () => currentUser?.id ?? null,
  anonymousUserId: true,
});
```

When `userId` gives `null` (or you omit it), the SDK reads the `dif_uid`
cookie in the browser. On the first visit it mints a random id and sets
the cookie: first-party, one year, `path=/`, `SameSite=Lax`, `Secure` on
HTTPS, not `httpOnly`. Later visits reuse it, so a visitor keeps one
variant. Set `anonymousCookieName` to use another cookie name.

- Page views carry `anon: true` with this option, so dif counts a
  visitor, not a known user. Call `dif.identify(user.id)` when someone
  signs in to send their real id without `anon`.
- On a server there is no cookie jar, so the SDK mints nothing and SSR
  renders control. To bucket on the server too, mint the cookie in your
  middleware and pass it as `userId`.
- With `consent: "required"`, the SDK does not read or set the cookie
  until `dif.consent(true)`. Until then the visitor has no user id:
  experiments show control and send no exposure, with no warning. After
  `dif.consent(true)` the SDK reads or mints the cookie and uses it.
- Decide with your own legal advice whether the cookie needs consent in
  your market.

## Wiring audiences

Every entry in `dif/config.yaml`'s `audience_attributes` is paired with a
resolver file at `dif/audiences/<name>.ts`. `dif build` tree-shakes the folder
against the attributes your active experiments reference, and emits a wired
`dif/generated/audiences.ts` that exposes a single `attributes(overrides)`
helper. Pass it straight to `dif.init`:

```ts
import { attributes } from "../dif/generated/audiences";

dif.init({
  userId: () => currentUser?.id ?? null,
  attributes: () => attributes({
    plan: currentUser?.plan,   // app-context override; wins on overlap
  }),
});
```

`dif init` scaffolds two starters: `audiences/locale.ts` (returns
`navigator.language`) and `audiences/device_type.ts` (returns
`"mobile" | "tablet" | "desktop"` via `matchMedia`). Both return `null` on
the server, which fails the predicate match closed during SSR. Add your own
file (`audiences/returning_visitor.ts`, etc.) and a matching
`audience_attributes` entry to extend the set; `dif validate` errors with
`E008` if a declared attribute has no resolver, and warns with `W002` if an
orphan resolver has no declaration.

## Experiment assignment

```ts
const cta = dif("checkout-cta-v2", {
  control: () => "Place order",
  variant_a: () => "Get it today",
});

// at the render site
<button>{cta()}</button>;
```

The experiment definitions come from `dif/generated/client.ts`, a
side-effect module emitted by `dif build`. Importing it once at boot
registers every active experiment (variants, weights, salt, audience) with
the SDK; after that, every `dif()` call resolves locally.

Variant resolution is deterministic, sticky per user, and byte-compatible
with `dif-core` (Rust). One exposure event fires per `(experiment, user)`
per page load. In the browser with cloud delivery, it also stays quiet across
page loads; see [Exposure dedup](#exposure-dedup).

## Exposure dedup

Within one page load, an exposure fires once per `(experiment, user)`.

In the browser, with cloud delivery, the SDK also remembers what it sent. It
keeps one `localStorage` entry per experiment and user:

```
dif:exp:v1:<experiment>:<user hash>  →  { "variant": "…", "until": <unix ms> }
```

`<user hash>` is the first 8 bytes of the SHA-256 of the user id, in hex, so the
key never holds a raw user id such as an email. Two users on one browser that
share a hash would cost one extra or one skipped exposure. That is rare enough
to accept.

- An exposure fires when the entry is absent, expired, or names another
  variant. A reassignment still fires, so you can see it in the results.
- The entry is written **only after dif analytics answers 2xx** for the request
  that held the exposure. With [batching](#batching-and-retries) that is the
  batch, so the entry can follow the exposure by a few seconds. If the batch
  fails or the page closes first, nothing is written and the exposure fires
  again on the next load.
- An entry lasts 30 days from the send that wrote it. An entry whose `until`
  is more than 30 days ahead (a clock that ran fast, or an edit) counts as
  expired.
- The first exposure on each page load removes entries that are expired,
  malformed or too far ahead.
- If `localStorage` is missing or throws (private mode, blocked storage), the
  SDK dedupes per page load only.
- With `events: custom`, your handler decides what is delivered, so dedup stays
  per page load and no entry is written.
- On the server there is no `window`, so nothing is saved. `assign()` never
  fires an exposure. A bare `dif()` call with a `userId` set can still fire one,
  deduped per process only.

## Consent

Set `consent: "required"` to hold every event until the visitor answers.
Page views, tracks and exposures wait, up to 50 events. Call
`dif.consent(true)` to send them. `dif.consent(false)` drops them and
all later events. Call `dif.consent()` after `dif.init`. An earlier call
is ignored. With `anonymousUserId: true`, the `dif_uid` cookie also waits
for `dif.consent(true)`; see "Anonymous visitors".

```ts
dif.init({ publishableKey, userId, consent: "required" });
cmp.onChange((c) => dif.consent(c.analytics === true)); // your CMP callback
```

## Event ids

Every exposure and every `dif.track()` or `DifServer.track()` call carries an
`event_id`: a UUIDv7 in lowercase form, made when the event is created. Cloud
handlers that do not read `event_id` ignore it. Custom handlers receive it on
the event object.

## Metric tracking

```ts
// Simple conversion
dif.track("completed_checkout");

// Revenue with value
dif.track("revenue", { value: 49, currency: "USD" });

// With overrides
dif.track("article_read", {
  userId: "u_42",                 // override the configured resolver
  props: { article_id: "a_91" },  // arbitrary extras
});
```

Calls are fire-and-forget. Events queue and go out in batches using `fetch`
with `keepalive: true`; see [Batching and retries](#batching-and-retries). Each
event carries an `event_id` (see [Event ids](#event-ids)). The call never
throws; bad analytics must not crash a render. When `publishableKey` isn't
configured, the call logs to `console.debug` and drops.

## Batching and retries

In the browser, with cloud delivery, exposures and `dif.track()` events go
through one queue per endpoint (`/v1/exposure` and `/v1/track`).

- **When it sends.** At 20 queued events, when the queued events would pass
  16,000 bytes, 2 seconds after the first queued event, on `pagehide`, and when
  the page turns hidden. Each send is one `keepalive` `fetch` with a JSON
  array.
- **Body size.** A body is at most 60,000 bytes, and about 16,000 bytes unless
  one event is larger. A single event over 60,000 bytes is dropped with a
  console warning.
- **Checks before queueing.** Each event is checked against the rules of the
  cloud handlers (for example `experiment`, `variant`, `metric` and `user_id`
  must be non-empty strings, `bucket` and `value` must be finite numbers, and
  `fired_at` must be a time `Date` can hold, and no stored string, props key or
  props value may hold a lone surrogate or U+0000). An event that fails is dropped
  alone with a console warning, so one bad event does not cost its batch. The
  SDK shows up to 20 such warnings.
- **Retries.** A network error, a 5xx or a 429 is tried again, at most 3
  times: after about 1, 2 and 4 seconds, each wait cut to between half and all
  of that, and no shorter than `Retry-After` (up to 30 seconds). A retry sends
  the same body, so the same `event_id`s. Browsers hide `Retry-After` from
  cross-origin responses unless the server lists it in
  `Access-Control-Expose-Headers`.
- **Answers the SDK cannot read.** In the browser, the 400, 401 and 503
  answers of dif analytics carry no CORS headers, so a cross-origin page
  cannot read them. The
  `fetch` fails like a network error: the SDK sends the same body up to 3 more
  times and then drops the batch. This is why the checks before queueing
  matter. The other answers of dif analytics (202, 403, 429 and 500) can be read.
  Where the page can read a 4xx answer (for example `DifServer` on the same
  origin), it is not retried. A 400 for a batch that names the event drops that
  event and sends the rest. A 400 that names none sends the batch again in two
  halves.
- **Page close.** On `pagehide` and when the page turns hidden, the SDK sends
  what is queued and any batch that waits to retry, at once. A request already
  sent with `keepalive` is not sent twice, because the browser lets it finish.
  After the page is hidden, a new event goes out at once until the page shows
  again. The browser limits the `keepalive` requests in flight to
  64 KiB together. The byte limit on each queue keeps what is left at page
  close well under that, and a `keepalive` request that fails at page close is
  sent again as two smaller requests, down to one event. Events can still be
  lost at page close when many batches wait to retry together, or when one
  event is close to 60,000 bytes and the browser has no quota left.
- **Dedup entries.** A batch's exposures get their `localStorage` entries only
  after that batch answers 2xx; see [Exposure dedup](#exposure-dedup).

`await dif.flush()` sends the queue at once and resolves when each event is sent
or lost. It is useful before a hard redirect, and in tests.

Where the page cannot report that it is closing (no `window`, such as on a
server), there is no batching: each event is sent at once, in a request of one
event, and the same checks and retries apply.

## Server-side

For server-side tracking (route handlers, server actions, background jobs)
import `DifServer` from the `/server` subpath. It takes a **secret** token
(`dif_<env>_…`), not a publishable key:

```ts
import { DifServer } from "@dif.sh/sdk/server";

const dif = new DifServer({ apiKey: process.env.DIF_KEY });

await dif.track({
  metric: "completed_checkout",
  userId: user.id,
  value: 49,
  currency: "USD",
});
```

By default each `track()` call is one awaited request, with no retry, and the
SDK does not check the event first.

For many events, opt in to batching:

```ts
const dif = new DifServer({
  apiKey: process.env.DIF_KEY,
  batch: true,                      // or { size: 100, intervalMs: 1000 }
});

await dif.track({ metric: "job_done", userId: job.userId }); // resolves once queued
await dif.flush();  // send what is queued; resolves when each event is sent or lost
await dif.close();  // flush, then stop batching
```

With `batch`, events are checked, queued and sent as arrays of up to `size`
events (default 20, at most 500) every `intervalMs` (default 2000), in bodies
of at most 60,000 bytes. Failures are retried as in [Batching and
retries](#batching-and-retries). `track()` resolves when the event is queued, so
call `flush()` or `close()` before the process ends, or the last events can be
lost. After `close()`, each `track()` is one request again.

Page views from a server go through `page()`. It needs a `userId`, and the
`url` must be an absolute http(s) URL. The SDK drops the fragment and keeps
only the UTM params, `ref` and click-id names. It sends to
`ingestUrl` (default `https://ingest.difdb.com`) at `/v1/batch`, one awaited
request, or queued when `batch` is on. `track()` still goes to `apiUrl`.

```ts
await dif.page({ url: "https://example.com/pricing", userId: user.id });
```

Mint the secret key (`dif_live_…` / `dif_test_…`) in dif analytics under
Settings → Keys → Server keys. dif analytics shows it once. Never put it in a
browser bundle: it writes events as the project. If one leaks, revoke it
in the same card and mint a new one.

## React

The `@dif.sh/react` package provides a `<DifProvider>` and a `useDif()`
hook so React apps can call `track` from anywhere in the tree:

```tsx
import { DifProvider, useDif } from "@dif.sh/react";

<DifProvider
  config={{
    project: "acme-shop",
    publishableKey: "dif_pk_live_…",
    userId: () => currentUser?.id ?? null,
  }}
>
  <App />
</DifProvider>;

// inside a component
const { track } = useDif();
useEffect(() => track("completed_checkout"), []);
```

`useDif()` also returns `page` and `identify`. Keep `pageViews` off and add
the [tracking script](#tracking-script) with the site key for page views. With
a project key, `page` and `identify` traits do not arrive today (see the known
limit above).

## Tracking script

For site analytics without a build step, load the tracking script from
`cdn.dif.sh`. It is the package's `dist/script.js` (also
`@dif.sh/sdk/script.js`), at most 2,000 bytes gzipped.

```html
<script defer src="https://cdn.dif.sh/s/v1.js"
        data-key="dif_site_live_…"></script>
```

`v1.js` gets each new stable release of the script, with a one-hour cache. A
change that breaks the script's contract ships as `v2.js`, not in `v1.js`.

To pin one version, load its file and check it with Subresource Integrity.
Versioned files never change, so the hash stays valid:

```html
<script defer src="https://cdn.dif.sh/s/0.9.0.js"
        integrity="sha384-6MrgwPHhCq0eFNXfC1QRFs2HjRSBOKmbgO0OMAcZQF+5VmEioFyomMnN0+X3yYas"
        crossorigin="anonymous"
        data-key="dif_site_live_…"></script>
```

To upgrade a pinned script, change the version in `src` and the `integrity`
hash together. For another version, compute the hash with:

```sh
curl -s https://cdn.dif.sh/s/<version>.js | openssl dgst -sha384 -binary | openssl base64 -A
```

If your site sends a Content Security Policy, allow the CDN and the collector:

```
script-src https://cdn.dif.sh;
connect-src https://ingest.difdb.com;
```

Both `fetch` and `navigator.sendBeacon` fall under `connect-src`. If you set
`data-host`, list that origin in `connect-src` instead.

| Attribute | Default | Meaning |
|---|---|---|
| `data-key` | required | Site key (`dif_site_…`) |
| `data-host` | `https://ingest.difdb.com` | Collector base URL |
| `data-auto` | `true` | Send a page view on load and on SPA navigation |
| `data-spa` | `history` | `history`, `hash` (`#/route` becomes the path) or `off` |
| `data-domains` | none | Comma list of hostnames. Elsewhere the script sends nothing |
| `data-user-id` | none | The signed-in user's id |
| `data-consent` | `none` | `required`: hold up to 50 events until `dif.consent(true)` |
| `data-respect-dnt` | `false` | `true`: send nothing under Do Not Track or Global Privacy Control |

It adds `window.dif.page()`, `window.dif.track(name, props)`,
`window.dif.identify(id | null, traits?)` and `window.dif.consent(bool)`, and
does not replace a `window.dif` that is already there. A click on an element
with `data-dif-event="signup"` sends a `signup` track, with the element's
`data-dif-prop-*` attributes as props. The script sets no cookie and uses no
storage. Each event is one request; a network error or a 5xx is tried once
more after 2 seconds. Page views come only from the script. If the app also
uses the SDK, keep the SDK's `pageViews` off and its project key in
`dif/config.yaml`, so page views are not counted twice.

The site key must list your site in its allowed origins, and site
analytics must be on for the project: the collector answers 403 otherwise, and
the script then stops sending for that page load. Do not proxy the collector
through your own domain. Every visitor would then arrive from your server's IP,
so distinct visitors would merge and the per-IP limit would flag their events.

### Hosting the script yourself

You can also serve the file from your own site instead of the CDN. Only the
script file moves; its events still go straight to `https://ingest.difdb.com`.

1. Copy the file out of the package and put the version in its name, so it
   can be cached for good:

   ```sh
   npm install @dif.sh/sdk@0.9.0
   cp node_modules/@dif.sh/sdk/dist/script.js public/js/dif-0.9.0.js
   ```

   Without a Node project, `npm pack @dif.sh/sdk@0.9.0` downloads the package
   as a tarball; the file is `package/dist/script.js` inside it.

2. Load it with the same `data-*` attributes as above:

   ```html
   <script defer src="/js/dif-0.9.0.js"
           data-key="dif_site_live_…"
           data-domains="example.com,www.example.com"></script>
   ```

   `data-key` is required. `data-domains` keeps local and preview hosts from
   sending billed page views. Add `data-spa="hash"`, `data-user-id`,
   `data-consent="required"` or `data-respect-dnt="true"` as your site needs
   (see the table above). Leave `data-host` unset in production.

3. If your site sends a Content Security Policy, allow the collector. The
   script is on your own origin, so `'self'` covers it:

   ```
   script-src 'self';
   connect-src 'self' https://ingest.difdb.com;
   ```

   Both `fetch` and `navigator.sendBeacon` fall under `connect-src`. If you set
   `data-host`, list that origin instead.

To upgrade, copy the new version's file under its new name and change the
`src`. A file you serve with a long cache must never change in place.

## What this package does, what it doesn't

**Does:**
- Variant lookup against the generated experiment spec.
- Deterministic SHA-256 bucketing, byte-compatible with `dif-core` (Rust).
- Audience predicate evaluation and exclusion-group arbitration. Within a
  group, the SDK picks the same winner as `dif qa` (sorted by created date,
  then id), so the CLI and the runtime agree on who sees what.
- One exposure event per `(experiment, user)` per page load, and in the
  browser with cloud delivery, once per 30 days until the variant changes.
  Delivered per the `events` config from `dif build`: cloud mode posts to
  dif analytics, custom mode calls your `dif/events/exposure.ts` handler.
- An `event_id` (UUIDv7) on every exposure and track.
- Metric tracking (`dif.track`): to dif analytics in cloud mode, or your
  `dif/events/track.ts` handler in custom mode. Server tracking is cloud-only.

- In the browser, batches events and retries failures (3 times, same body, same
  `event_id`s). `DifServer` does the same when you opt in with `batch`.

**Does not:**
- Buffer offline. After the retries fail, or when the page closes before a
  send, the event is gone.
- Compute lift, p-values, or any analytics. That's the job of dif analytics.

## Preview & QA forcing

The SDK honors a `?_dif=` URL param / `_dif` cookie so QA, designers, and
PMs can force a variant by clicking a link. A forced assignment **never
fires an exposure**. The framework adapters (`@dif.sh/svelte`,
`@dif.sh/react`) wire this up automatically; in a vanilla app, call
`syncOverrides()` once after `dif.init`:

```ts
import { dif, syncOverrides, mountDifPreview } from "@dif.sh/sdk";
dif.init({ /* … */ });
syncOverrides();   // reads ?_dif / the _dif cookie → session-scoped forces
mountDifPreview(); // optional badge: active forces + a one-click clear
```

Link form (matches `dif qa --preview-url`): `?_dif=exp=variant,exp2=variant2`;
`?_dif=off` clears. Also `dif.setOverrides({ exp: "variant" })` /
`dif.getOverrides()`. Pass `syncOverrides({ allow: false })` to gate by env.
