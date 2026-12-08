import { create } from 'zustand';
import { persist } from 'zustand/middleware';
import type { FormatChoice } from './types';
import { DEFAULT_FORMAT } from './formats';

interface SettingsState {
  defaultFormat: FormatChoice;
  /** Custom download folder. When undefined, OS default Downloads dir is used. */
  downloadFolder?: string;
  /** Android: leaving the app while the bubble plays turns it into a
   *  system picture-in-picture window. Off by default (experimental). */
  floatingOverApps: boolean;
  setDefaultFormat: (format: FormatChoice) => void;
  setDownloadFolder: (folder: string | undefined) => void;
  setFloatingOverApps: (on: boolean) => void;
  reset: () => void;
}

const INITIAL = {
  defaultFormat: DEFAULT_FORMAT,
  downloadFolder: undefined,
  floatingOverApps: false,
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
      version: 2,
    },
  ),
);
