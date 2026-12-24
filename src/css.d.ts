/// <reference types="vite/client" />

interface ImportMetaEnv {
  /** The Skytrace backend to read, set at build time. `?api=` overrides it for one page load. */
  readonly VITE_SKYTRACE_API?: string;
}
