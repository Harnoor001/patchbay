import {
  ArrowDownToLine, ArrowUp, Box, Check, ChevronDown, ChevronRight, CircleAlert, Copy, CornerDownLeft, Download, Ellipsis, Eye, EyeOff, FileKey, Folder, FolderPlus,
  KeyRound, ListFilter, Lock, Pencil, Pin, PinOff, Plus, Radar, RotateCw, Search, Share, Trash2, TriangleAlert, Unplug, X, ExternalLink, CopyPlus, FolderSearch, Terminal, UserKey, Columns2, File, Gauge, Globe,
  House, Keyboard, Laptop, Play, Rows2, ScrollText, Square, Upload,
} from "lucide-react";
import type { ReactNode } from "react";
import { rem } from "./Jack";

const lucide = {
  import: ArrowDownToLine, check: Check, down: ChevronDown, right: ChevronRight, alert: CircleAlert, copy: Copy, enter: CornerDownLeft, download: Download,
  more: Ellipsis, eye: Eye, eyeOff: EyeOff, fileKey: FileKey, folder: Folder, folderPlus: FolderPlus, key: KeyRound, filter: ListFilter, lock: Lock,
  edit: Pencil, pin: Pin, unpin: PinOff, plus: Plus, probe: Radar, reload: RotateCw, search: Search, share: Share, trash: Trash2, warn: TriangleAlert,
  unplug: Unplug, close: X, external: ExternalLink, duplicate: CopyPlus, reveal: FolderSearch, terminal: Terminal, agent: UserKey,
  up: ArrowUp, box: Box, splitRight: Columns2, splitDown: Rows2, file: File, gauge: Gauge, globe: Globe, home: House, keyboard: Keyboard, laptop: Laptop, play: Play, log: ScrollText,
  stop: Square, upload: Upload,
};

// The places in the app, drawn from its own parts: sockets, cords and panels.
const own: Record<string, ReactNode> = {
  overview: (
    <>
      <circle cx="5" cy="6" r="2.6" />
      <circle cx="19" cy="18" r="2.6" />
      <path d="M7.6 6.2c6 .6 2.6 11 8.8 11.6" />
    </>
  ),
  hosts: (
    <>
      <rect x="3" y="4" width="18" height="7" rx="1.8" />
      <rect x="3" y="13" width="18" height="7" rx="1.8" />
      <circle cx="7" cy="7.5" r="1" fill="currentColor" stroke="none" />
      <circle cx="7" cy="16.5" r="1" fill="currentColor" stroke="none" />
      <path d="M12 7.5h5M12 16.5h5" />
    </>
  ),
  keys: (
    <>
      <circle cx="7.5" cy="12" r="4" />
      <path d="M11.5 12H21M17.5 12v3.2M20.9 12v2.4" />
    </>
  ),
  sessions: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2.4" />
      <path d="m7 9.5 3 2.7-3 2.7M12.6 15.2H17" />
    </>
  ),
  ports: (
    <>
      <path d="M12 3v4.6M12 16.4V21" />
      <circle cx="12" cy="12" r="3.6" />
      <circle cx="12" cy="12" r="0.9" fill="currentColor" stroke="none" />
      <path d="M2.5 12h5.9M15.6 12h5.9" />
    </>
  ),
  commands: (
    <>
      <path d="M4 6.5h8.5M4 12h5.5M4 17.5h8.5" />
      <path d="m15 8.6 5.4 3.4-5.4 3.4z" />
    </>
  ),
  settings: (
    <>
      <path d="M4 7.5h7.4M16.6 7.5H20M4 16.5h3.4M12.6 16.5H20" />
      <circle cx="14" cy="7.5" r="2.6" />
      <circle cx="10" cy="16.5" r="2.6" />
    </>
  ),
};

export type IconName = keyof typeof lucide | "overview" | "hosts" | "keys" | "sessions" | "ports" | "commands" | "settings";

export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  const scaled = { width: rem(size), height: rem(size) };
  if (name in own) {
    return (
      <svg style={scaled} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.7} strokeLinecap="round" strokeLinejoin="round" aria-hidden>
        {own[name]}
      </svg>
    );
  }
  const L = lucide[name as keyof typeof lucide];
  return <L style={scaled} strokeWidth={1.7} aria-hidden />;
}
