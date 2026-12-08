import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { FormatChoice } from './types';
import { DEFAULT_FORMAT } from './formats';

interface SettingsState {
  defaultFormat: FormatChoice;
  /** Custom download folder. When undefined, OS default Downloads dir is used. */
  downloadFolder?: string;
  /** Android: leaving the app while the bubble plays turns it into a
   *  system picture-in-picture window. On by default. */
  floatingOverApps: boolean;
  setDefaultFormat: (format: FormatChoice) => void;
  setDownloadFolder: (folder: string | undefined) => void;
  setFloatingOverApps: (on: boolean) => void;
  reset: () => void;
}

const INITIAL = {
  defaultFormat: DEFAULT_FORMAT,
  downloadFolder: undefined,
  floatingOverApps: true,
};

export const useSettings = create<SettingsState>()(
  persist(
    (set) => ({
      ...INITIAL,
      setDefaultFormat: (defaultFormat) => set({ defaultFormat }),
      setDownloadFolder: (downloadFolder) => set({ downloadFolder }),
      setFloatingOverApps: (floatingOverApps) => set({ floatingOverApps }),
      reset: () => set(INITIAL),
    }),
    {
      name: 'patotube-settings',
      version: 3,
      // v3: the floating window over other apps became the default;
      // test builds stored it off without the user choosing so.
      migrate: (persisted, version) => {
        const state = (persisted ?? {}) as Partial<SettingsState>;
        return version < 3 ? { ...state, floatingOverApps: true } : state;
      },
    },
  ),
);
