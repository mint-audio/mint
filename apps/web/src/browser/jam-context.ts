import { createContext, useContext } from "react";
import type { JamSettings } from "./jam-api";
import type { JamView } from "./jam-state";

export interface JamApi {
  jam: JamView | null;
  selfId: string;
  /** Loading the Jam the listener already belongs to. */
  checking: boolean;
  busy: boolean;
  panelOpen: boolean;
  /** Whether this device is the one playing the Jam's audio for the listener. */
  listening: boolean;
  /** The listener's audio device elsewhere (or here), if any. */
  audioDevice: { id: string; name: string } | null;
  setListening: (value: boolean) => void;
  controls: boolean;
  canAddSongs: boolean;
  openPanel: () => void;
  closePanel: () => void;
  create: (name?: string) => Promise<boolean>;
  /** `listen` also plays the Jam on this device; without it the listener just adds songs. */
  join: (code: string, listen: boolean) => Promise<boolean>;
  leave: () => Promise<void>;
  end: () => Promise<void>;
  add: (trackIds: string[], playNext?: boolean) => Promise<boolean>;
  remove: (entryId: string) => Promise<void>;
  move: (entryId: string, toIndex: number) => Promise<void>;
  jump: (entryId: string) => Promise<void>;
  settings: (patch: JamSettings) => Promise<void>;
  rotateCode: () => Promise<void>;
  removeMember: (userId: string) => Promise<void>;
}

export const JamContext = createContext<JamApi | null>(null);
export const useJam = () => useContext(JamContext);

