// @dif.sh/sdk — browser entrypoint.
//
// `dif` is a callable object: it works as a function for experiment assignment
// AND carries methods for init / track. This lets the cloud-page snippets
// (`dif.init`, `dif.track`) coexist with existing call sites (`dif("id", branches)`).

import { difCall, __register, __resetRegistry } from "./core.js";
import { __resetExposures } from "./exposure.js";
import {
  setState,
  resetState,
  setOverrides,
  getOverrides,
  getState,
  type DifInitConfig,
} from "./config.js";
import { consent, __resetConsent } from "./consent.js";
import { track } from "./track.js";
import { page, type PageOptions } from "./page.js";
import { identify, __resetIdentity } from "./identify.js";
import { __resetVisitor } from "./visitor.js";
import { startPageViews, __resetPageViews } from "./page-views.js";
import { __tapElements, setElementSink } from "./elements.js";
import { __resetBatchState } from "./sinks/batch.js";
import type { DifConfig, DifProps, TrackName, TrackOptions } from "./types.js";

/** Public type of the `dif` export. Function call signature + method bag. */
export interface DifFn {
  <V extends string, R>(id: string, branches: Record<V, () => R>): () => R;
  /** Initialize the SDK. Call once at app boot. */
  init(config: DifInitConfig): void;
  /** Fire a metric event. A tracking plan limits the names and props. */
  track<N extends string>(metric: TrackName<N>, opts?: TrackOptions<N>): void;
  /** Send one page view. */
  page(opts?: PageOptions): void;
  /**
   * Set the user id. Null clears it.
   * Traits also send an identify event.
   */
  identify(userId: string | null, traits?: DifProps): void;
  /**
   * Answer the consent gate set by `init({ consent: "required" })`.
   * `true` sends held events. `false` drops them and later ones.
   */
  consent(granted: boolean): void;
  /** Sends queued events. Resolves when all are settled. */
  flush(): Promise<void>;
  /** Set the active QA/preview forces (experiment id → variant). `{}` clears. */
  setOverrides(overrides: Record<string, string>): void;
  /** The active QA/preview forces. */
  getOverrides(): Record<string, string>;
  /**
   * Legacy alias for {@link DifFn.init}. Accepts the older config shape.
   * @deprecated Use `dif.init(...)`.
   */
  configure(config: DifConfig | DifInitConfig): void;
}

function flush(): Promise<void> {
  return getState()?.flush() ?? Promise.resolve();
}

function init(config: DifInitConfig): void {
  setState(config);
  startPageViews(config.pageViews);
}

function configure(config: DifConfig | DifInitConfig): void {
  setState(config);
  startPageViews((config as DifInitConfig).pageViews);
}

export const dif: DifFn = Object.assign(difCall, {
  init,
  track,
  page,
  identify,
  consent,
  flush,
  setOverrides,
  getOverrides,
  configure,
});

// Legacy named export so customer code that imported `configure` directly
// still compiles after the rename. Same body as `dif.configure`.
export { configure };

// Internal hooks (used by the generated client.ts + tests).
export { __register };
export function __reset(): void {
  __resetRegistry();
  __resetExposures();
  resetState();
  setElementSink(null);
  __tapElements(null);
  __resetBatchState();
  __resetIdentity();
  __resetVisitor();
  __resetPageViews();
  __resetConsent();
}

// SSR-safe assignment primitives — used by framework adapters (e.g. @dif.sh/svelte)
// to assign on the server without firing exposures or touching the init singleton.
export { assign, registered, getSpec, recordExposure } from "./core.js";
export type { AssignContext, Assignment } from "./core.js";
export { bucket, selectVariant, saltFor, BUCKET_NAMESPACE } from "./bucket.js";

// QA / preview overrides — `?_dif=` URL param + `_dif` cookie support.
export { setOverrides, getOverrides } from "./config.js";
export {
  parseOverrides,
  serializeOverrides,
  syncOverrides,
  clearOverrides,
  mountDifPreview,
} from "./overrides.js";
export type { SyncOverridesOptions, MountPreviewOptions } from "./overrides.js";

// Re-exports — types and the built-in cloud delivery.
export type {
  AttrValue,
  AttributeBag,
  AudienceFn,
  DifConfig,
  DifInitConfig,
  DifProps,
  DifPropValue,
  EventsConfig,
  ExperimentSpec,
  ExposureEvent,
  IdentifyEvent,
  MetricEvent,
  PageEvent,
  Sink,
  TrackedEventName,
  TrackName,
  TrackedEvents,
  TrackOptions,
  TrackProps,
  UserIdFn,
} from "./types.js";
export type { PageOptions } from "./page.js";
export { cloudSink, cloudTrack } from "./sinks/cloud.js";
