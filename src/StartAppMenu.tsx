import { invoke } from '@tauri-apps/api/core';
import { ArrowLeft, Check, ChevronRight, Folder, Heart, Menu as MenuIcon, RotateCw } from 'lucide-react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { StartApp } from './startAppCatalog';
import type { StartAppFolder } from './startLayout';

type ShellItem =
  | { kind: 'separator' }
  | { kind: 'command'; label: string; id: number; disabled: boolean; checked: boolean }
  | { kind: 'submenu'; label: string; items: ShellItem[]; disabled: boolean };

interface ShellMenu { session: number; items: ShellItem[] }

export interface StartAppMenuTarget {
  app: StartApp;
  button: HTMLButtonElement;
  x: number;
  y: number;
}

export function StartAppMenu({ target, favorite, canFavorite, folders, dismiss, onFavorite, onAddToFolder, onRefreshIcon, onCommand, onWindowsMenu }: {
  target: StartAppMenuTarget;
  favorite: boolean;
  canFavorite: boolean;
  folders?: StartAppFolder[];
  dismiss: (restoreFocus?: boolean) => void;
  onFavorite: () => void;
  onAddToFolder: (folderId: string) => void;
  onRefreshIcon: () => void;
  onCommand: (session: number, command: number) => void;
  onWindowsMenu: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const [shell, setShell] = useState<ShellMenu | null>();
  const [submenus, setSubmenus] = useState<Extract<ShellItem, { kind: 'submenu' }>[]>([]);
  const [folderMenu, setFolderMenu] = useState(false);
  const current = submenus.at(-1);
  const items = current?.items ?? shell?.items ?? [];

  useEffect(() => {
    let alive = true;
    void invoke<ShellMenu>('read_start_app_menu', { id: target.app.id }).then(
      (result) => { if (alive) setShell(result); },
      () => { if (alive) setShell(null); },
    );
    return () => { alive = false; };
  }, [target.app.id]);

  useLayoutEffect(() => {
    const element = menu.current;
    if (!element) return;
    const position = () => {
      const { width, height } = element.getBoundingClientRect();
      element.style.left = Math.max(6, Math.min(target.x, innerWidth - width - 6)) + 'px';
      element.style.top = Math.max(6, Math.min(target.y, innerHeight - height - 6)) + 'px';
    };
    position();
    window.addEventListener('resize', position);
    return () => window.removeEventListener('resize', position);
  }, [target, shell, submenus, folderMenu]);

  useLayoutEffect(() => {
    menu.current?.querySelector<HTMLButtonElement>('button:enabled')?.focus();
  }, [submenus, folderMenu]);

  useEffect(() => {
    const closeOutside = (event: PointerEvent) => {
      if (!menu.current?.contains(event.target as Node)) dismiss();
    };
    window.addEventListener('pointerdown', closeOutside);
    return () => window.removeEventListener('pointerdown', closeOutside);
  }, [dismiss]);

  const back = () => {
    if (folderMenu) setFolderMenu(false);
    else setSubmenus((previous) => previous.slice(0, -1));
  };

  return <div className="start-app-menu" ref={menu} role="menu" aria-label={folderMenu ? 'Add to folder' : current?.label ?? `${target.app.name} actions`}
    onContextMenu={(event) => event.preventDefault()} onKeyDown={(event) => {
      const { key, currentTarget } = event;
      if (key === 'Escape' || key === 'Tab') {
        event.stopPropagation();
        event.preventDefault();
        if (key === 'Escape' && (current || folderMenu)) back();
        else dismiss(true);
        return;
      }
      if (key === 'ArrowLeft' && (current || folderMenu)) { event.preventDefault(); back(); return; }
      if (key === 'ArrowRight' && (event.target as HTMLElement).matches('button[aria-haspopup="menu"]')) {
        event.preventDefault();
        (event.target as HTMLButtonElement).click();
        return;
      }
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key)) return;
      event.preventDefault();
      const buttons = [...currentTarget.querySelectorAll<HTMLButtonElement>('button:enabled')];
      const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
      const next = key === 'Home' ? 0 : key === 'End' ? buttons.length - 1
        : (index + (key === 'ArrowDown' ? 1 : buttons.length - 1)) % buttons.length;
      buttons[next]?.focus();
    }}>
    {current || folderMenu ? <button type="button" role="menuitem" onClick={back}><ArrowLeft size={15} />Back</button>
      : <><button type="button" role="menuitem" disabled={!canFavorite} onClick={onFavorite}>
        <Heart size={15} fill={favorite ? 'currentColor' : 'none'} />{favorite ? 'Remove from favorites' : 'Add to favorites'}
      </button>
      {!!folders?.length && <button type="button" role="menuitem" aria-haspopup="menu"
        disabled={!canFavorite} onClick={() => setFolderMenu(true)}>
        <Folder size={15} /><span>Add to folder</span><ChevronRight size={14} />
      </button>}
      <button type="button" role="menuitem" onClick={onRefreshIcon}><RotateCw size={15} />Refresh icon</button>
    </>}
    <div role="separator" />
    {folderMenu ? folders?.map((folder) => {
      const included = folder.appKeys.includes(target.app.favoriteKey);
      return <button key={folder.id} type="button" role="menuitem" disabled={!canFavorite || included}
        onClick={() => onAddToFolder(folder.id)}><Folder size={15} /><span>{folder.name}</span>{included && <Check size={14} aria-label="Already added" />}</button>;
    }) : <>
      {shell === undefined && <div className="start-app-menu-status" role="status">Loading Windows actions…</div>}
      {items.map((item, index) => {
        if (item.kind === 'separator') return <div key={index} role="separator" />;
        if (item.kind === 'submenu') return <button key={index} type="button" role="menuitem" aria-haspopup="menu"
          disabled={item.disabled} onClick={() => setSubmenus((previous) => [...previous, item])}>
          <span>{item.label}</span><ChevronRight size={14} />
        </button>;
        return <button key={index} type="button" role={item.checked ? 'menuitemcheckbox' : 'menuitem'}
          aria-checked={item.checked || undefined} disabled={item.disabled}
          onClick={() => { if (shell) onCommand(shell.session, item.id); }}>
          {item.checked && <Check size={14} />}<span>{item.label}</span>
        </button>;
      })}
      {!current && <>{items.length > 0 && <div role="separator" />}
        <button type="button" role="menuitem" onClick={onWindowsMenu}><MenuIcon size={15} />Windows menu</button>
      </>}
    </>}
  </div>;
}
