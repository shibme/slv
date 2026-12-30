/** What SLV tells the page. */

export interface Environment {
  key: string;
  /** The same for both kinds of keys of an environment. */
  owner: string;
  name: string | null;
  email: string | null;
  type: 'user' | 'service' | '' | null;
  tags: string[] | null;
  isQuantumSafe: boolean;
  /** Its name is in the profile. */
  isKnown: boolean;
  isMe: boolean;
  isRoot: boolean;
  /** Which service opens its key, or `password`. */
  binding?: string;
}

export interface Item {
  name: string;
  isPlain: boolean;
  value?: string;
  sealed?: string;
  at?: number;
  fingerprint?: string;
  isDamaged?: boolean;
}

export interface Vault {
  path: string;
  folder: string;
  file: string;
  version: string;
  name: string;
  namespace: string;
  type: string;
  publicKey: string;
  isQuantumSafe: boolean;
  hasFingerprints: boolean;
  isOpen: boolean;
  items: Item[];
  readers: Environment[];
}

/** Something that has happened to a secret, to a reader, or to the vault itself */
export interface Change {
  type: 'created' | 'broughtBack' | 'deleted' | 'moved' | 'unreadable' | 'unknown' | 'newKey' | 'name' | 'namespace' | 'type' | 'accessAdded' | 'accessRemoved' | 'secretAdded' | 'secretChanged' | 'secretRemoved' | 'secretEncrypted' | 'secretDecrypted';
  name?: string;
  reader?: Environment;
  /** Of a detail of the vault, or of a secret that isn't encrypted */
  value?: string;
  isPlaintext?: boolean;
  /** The commit that still has the value. Without one, it is only in the file. */
  valueIn?: string;
  canRead?: boolean;
  /** It can come back, which may not take a key. */
  canRestore?: boolean;
  /** The vault has this value today. */
  isCurrent?: boolean;
  /** An older commit with the same value */
  sameAs?: string;
  /** The merge that has dropped this */
  lostIn?: string;
  /** Where the file was before */
  from?: string;
  reason?: string;
}

/** What somebody has changed with one commit. Without an ID, it isn't committed yet. */
export interface Step {
  commit?: string;
  shortId?: string;
  author?: string;
  email?: string;
  date?: string;
  message?: string;
  changes: Change[];
}

export interface History {
  /** The state of the file that this belongs to */
  version: string;
  isInGit: boolean;
  /** Why something is missing, and the command that gets it */
  gap: { reason: string; remedy: string } | null;
  /** The newest one comes first. */
  entries: Step[];
  /** The commit that has led to the value of today, for each secret. Nothing if it isn't committed yet. */
  lastChanges: Record<string, string | null>;
}

export interface Summary {
  path: string;
  folder: string;
  file: string;
  changed: number | null;
  name?: string;
  namespace?: string;
  secrets?: string[];
  readers?: number;
  isOpen?: boolean;
  error?: string;
}

export interface VaultList {
  vaults: Summary[];
  isComplete: boolean;
  onlyHere: boolean;
}

export interface Profile {
  name: string;
  isActive: boolean;
  canWrite?: boolean;
  environments?: number;
  root?: string | null;
  problem?: string | null;
  type?: 'git' | 'http';
  address?: string;
  branch?: string;
  isReadOnly?: boolean;
  hasCredentials?: boolean;
  syncedAt?: number;
  interval?: string;
}

export interface People {
  profile: Profile | null;
  self: Environment | null;
  inUse: Environment | null;
  root: Environment | null;
  list: Environment[];
}

interface Me {
  status: 'open' | 'closed' | 'none';
  problem: string | null;
  environment: Environment | null;
  isRegistered: boolean;
}

export interface Preferences {
  /** Without one, the page follows the system. */
  theme: 'light' | 'dark' | null;
  isGuideOpen: boolean;
  /** Somebody has folded the folders at the side away. */
  isTreeHidden: boolean;
}

export interface State {
  version: string;
  commit: string;
  builtAt: string;
  release: string;
  rust: string;
  platform: string;
  website: string;
  data: string;
  folder: string;
  idle: number;
  isRemote: boolean;
  preferences: Preferences;
  me: Me;
  profile: Profile | null;
}
