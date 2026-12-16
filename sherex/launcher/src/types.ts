export type Values = Record<string, string>
export type Tab = 'Play' | 'Setup' | 'Saves' | 'Settings' | 'Runtimes' | 'Console' | 'Shaders'
export type ProcessKind = 'play' | 'shaders' | 'profile'
export type SettingsTab = 'graphics' | 'upscaling' | 'keybinds' | 'game' | 'music' | 'advanced'
export type SprintMode = 'click' | 'hold' | 'tap' | 'holda'
export type PromptStyle = 'auto' | 'keys' | 'xbox' | 'playstation'
export type AutoCenterMode = 'auto' | 'off' | 'on'
export type LogFilter = 'all' | 'game' | 'shaders'
export type PresetId = 'ember' | 'obsidian' | 'paper' | 'zinc' | 'chalk' | 'ink' | 'pulso'
export type BackendPresetId = 'ember' | 'obsidian' | 'paper' | 'zinc' | 'chalk' | 'pulso'

export interface Paths {
  gameDir: string
  larpExe: string
  dataDir: string
  cacheDir: string
  bindings: string
  shaderReplace: string
}

export interface LaunchOptions {
  console: string
  resolution: string
  skipIntro: boolean
  streamBudget: number | null
  cardBudget: number | null
  ultimateEdition: boolean
  viceCityPack: boolean
  dlssPreset: string
  dlssInt8: string
  rt: string
  mipBias: number | null
  subrenderWorkers: number
  lazyPipelines: boolean
  perfOverlay: boolean
  ultrawide: boolean
  allowTearing: boolean
  vsync: boolean
  weatherFix: boolean
  dsTriggers: boolean
  dsTriggerStrength: string
  dsLightbar: string
  dsHaptics: boolean
  dstorageCacheGb: number | null
  useMfgUnlocker: boolean
  mfgUnlocker: string
  xemfgFrames: number
  xemfgNvidia: boolean
  keyboardMouse: boolean
  trueKeys: boolean
  asyncCompute: boolean
  deferLists: boolean
  rtHoldFrames: number | null
  autoUpdate: boolean
  shareLogs: boolean
  antiLag: boolean
  sherexDefaults: number
  /** Sherex AMD: 'stable' or 'test' (test releases offered too). */
  updateChannel: string
  /** Sherex AMD: the exclusive fullscreen the driver's Radeon Super Resolution needs. */
  exclusiveFullscreen: boolean
  rtOff: boolean
  sherexCustom: boolean
  /** Sherex AMD: LARP_ALIAS_OVERLAP_LIMIT=0 (less VRAM, may bring sparkles back). */
  vramSaver: boolean
  /** Sherex AMD: keeps LARP_ALIAS_OVERLAP_LIMIT on a card under 10 GB (no sparkles on water, more VRAM). */
  waterFix: boolean
  /** Sherex AMD: a picture of another aspect than the monitor's: 'stretch', 'crop' or 'bars'. */
  fillScreen: string
  /** Sherex AMD 1.16.28: the button prompts, LARP_PROMPTS: 'auto', 'playstation', 'xbox' or 'keys'. */
  prompts: string
  /** Sherex AMD 1.17: how a PlayStation pad comes in, LARP_DUALSENSE: 'auto', 'direct' or 'remapper'. */
  psPad: string
  /** Sherex AMD 1.17: "Segurar a VRAM", LARP_POOL_LIMIT: 'auto', 'off', 'scenes', 'game' or 'total'. */
  vramHold: string
  /** Sherex AMD 1.17: the card's use it holds at, LARP_POOL_LIMIT_MB (null: the system's limit). */
  vramHoldMb: number | null
  /** Sherex AMD 2.0: the detail governor, LARP_DETAIL_GOVERNOR: 'auto', 'on' or 'off'. */
  detailGovernor: string
  /** Sherex AMD 2.0: the cache generation this config cleaned for (cleanup::CACHE_EPOCH). */
  cacheEpoch: number
  /** Sherex AMD 1.16.28: the bundled Kerosene mod menu beside vodka.exe. */
  kerosene: boolean
  /** Sherex AMD 1.17: the bundled Lafy Music radio (on VISE) beside vodka.exe. */
  lafyMusic: boolean
}

/** Sherex AMD 1.17: the Lafy Music radio's own settings (launcher `lafy.rs`). */
export interface LafySettings {
  available: boolean
  installed: boolean
  dataDir: string
  musicDir: string
  defaultMusicDir: string
  links: string
  start: string
  spotify: boolean
  spotifyLaunch: boolean
  youtubeAutoDownload: boolean
}

export interface Theme {
  preset: string
  colors: Values
}

export interface Config {
  paths: Paths
  launch: LaunchOptions
  theme: Theme
}

export interface Definition {
  key: string
  label: string
  description: string
  choices: string[]
  defaultDetail: string | null
  advanced: boolean
  launchOnly: boolean
}

export interface Bootstrap {
  appVersion: string
  /** Sherex AMD: 'amd' (Sherex AMD) or 'rdna' (Sherex RDNA). */
  appEdition: string
  config: Config
  configPath: string
  defaultLaunch: LaunchOptions
  definitions: Definition[]
  notice: string | null
}

export interface UpdateInfo {
  currentVersion: string
  latestVersion: string
  updateAvailable: boolean
  releaseName: string
  releaseUrl: string
  notes: string
  assetUrl: string | null
  assetSize: number | null
  checksumsUrl: string | null
  source?: string
  /** Sherex AMD: the release sherex-compat.json names for this PC, and why. */
  recommended: boolean
  /** That release is older than the installed one (installed only when asked). */
  downgrade: boolean
  whyPt: string
  whyEn: string
  /** Sherex AMD: the edition of the release offered and of this launcher ('amd' / 'rdna'). */
  edition: string
  currentEdition: string
  /** The release offered is a test one (GitHub pre-release). */
  prerelease: boolean
  /** This PC's card is an older AMD one: Sherex RDNA is the version for it (picked by hand). */
  suggestRdna: boolean
}

/** Sherex AMD: a release in the version list (older, test and both editions). */
export interface ReleaseEntry {
  tag: string
  version: string
  edition: string
  prerelease: boolean
  name: string
  published: string
  notes: string
  url: string
  assetUrl: string
  assetName: string
  assetSize: number
  checksumsUrl: string | null
  installed: boolean
}

export interface UpdateProgress {
  stage: string
  message: string
  bytes: number
  total: number | null
}

export interface Hardware {
  gpu: string | null
  vramBytes: number | null
  logicalCores: number
  os: string
}

export interface ProcessStatus {
  kind: ProcessKind
  active: boolean
  message: string
  done: number | null
  total: number | null
  /** Sherex AMD: bytes of game files read while the shaders are looked for. */
  scanned: number | null
  scanTotal: number | null
  /** Sherex AMD: the game's pipelines made after the shaders. */
  pipelines: number | null
  pipelinesTotal: number | null
  failed: boolean
}

export interface LogLine {
  source: string
  text: string
}

export interface StoredLogLine extends LogLine {
  category: 'game' | 'shaders'
  timestamp: string
}

/** Sherex AMD: the latest crash report (`crashreport::Last`). */
export interface LastCrash {
  /** When its session started (`11/12/2026 12:43:54`). */
  when: string
  /** Whether that session was the last one (nothing ran after it). */
  fresh: boolean
  /** The lines the console showed at its end. */
  lines: string[]
}

export interface Package {
  id: string
  title: string
  detail: string
  folder: string
  status: 'Verified' | 'Installed' | 'Missing'
  missing: string[]
  mismatched: string[]
}

export interface RuntimeProgress {
  id: string
  message: string
  bytes: number
  total: number | null
}

export interface PathCheckState {
  state: 'ok' | 'missing' | 'optional' | 'error'
  detail: string
}

export interface ShaderStats {
  translated: number | null
  total: number | null
  cached: number | null
  pipelines: number | null
}

export interface LiveTelemetry {
  startedAt: number | null
  fps: number | null
  frameMs: number | null
}

export interface Bindings {
  sensitivity: number
  nativeAim: boolean
  aimSensitivity: number
  invertY: boolean
  menuMouse: boolean
  prompts: PromptStyle
  keyboardDriving: boolean
  vehicleAutoCenter: AutoCenterMode
  nativeActions: boolean
  wheelWeaponSwitch: boolean
  sprintMode: SprintMode
  keys: Record<string, string[]>
}

export interface BindingsPayload {
  path: string
  exists: boolean
  bindings: Bindings
}

export interface SetupCheck {
  id: string
  title: string
  status: 'ok' | 'warn' | 'bad' | 'info'
  detail: string
  fix?: string | null
  admin: boolean
  reboot: boolean
}

/** A `saves` folder of the game (Rust `saves::Source`). */
export interface SaveSource {
  saves: string
  label: string
  kind: 'current' | 'library' | 'backup' | 'pc'
  slots: number
  containers: number
  newest: number
  bytes: number
}

export interface SaveOverview {
  current: SaveSource | null
  currentDir: string
  library: string
  lastFound: string | null
  sources: SaveSource[]
}

/** Sherex AMD 2.1.28: one key line of TrueKeys' truekeys.ini (`truekeys_keys`). */
export interface TrueKeyLine {
  section: string
  line: number
  key: string
  actions: string
  note: string
}
