/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** The Skytrace backend to read, set at build time. `?api=` overrides it for one page load, for a local backend. */
  readonly VITE_SKYTRACE_API?: string;
}

/** Set by the build, and different for each one. */
declare const __BUILD_ID__: string;
