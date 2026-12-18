import React, { useEffect, useCallback } from 'react';
import { useSelector, useDispatch } from 'react-redux';
import { invoke } from '@tauri-apps/api/core';
import { WarpTabBar } from './WarpTabBar';
import { TerminalWithAI } from './TerminalWithAI';
import { NewTabModal } from './NewTabModal';
import { 
  selectAllTabs,
  selectActiveTab,
  createTab,
  setCreatingTab,
  updateTabTerminalId 
} from '../../store/slices/terminalTabSlice';
import { ShellType, SHELL_CONFIGS } from '../../types/terminal';
import { terminalLogger } from '../../utils/logger';

interface WarpStyleTerminalProps {
  className?: string;
}

export const WarpStyleTerminal: React.FC<WarpStyleTerminalProps> = ({ className = '' }) => {
  const dispatch = useDispatch();
  const tabs = useSelector(selectAllTabs);
  const activeTab = useSelector(selectActiveTab);
  const isCreatingTab = useSelector((state: any) => state.terminalTabs.isCreatingTab);
  const createdDefault = React.useRef(false);
  const latestTabs = React.useRef(tabs);
  const mounted = React.useRef(true);
  const ownedTerminals = React.useRef(new Map<string, string>());
  latestTabs.current = tabs;

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);

  // Create default tab (fish shell, home dir) on first load
  useEffect(() => {
    if (tabs.length === 0 && !createdDefault.current) {
      createdDefault.current = true;
      dispatch(createTab({
        shell: ShellType.FISH,
        title: 'Terminal',
        workingDirectory: '~'
      }));
    }
  }, [tabs.length, dispatch]);

  // Guard: track which tab IDs have a create_terminal call in-flight.
  // Without this, the effect re-runs on every tabs change (e.g. OSC 7 workingDirectory
  // update) and can race with an in-flight invoke, spawning a duplicate PTY.
  const creatingTabs = React.useRef<Set<string>>(new Set());

  useEffect(() => {
    const live = new Set(tabs.map(tab => tab.id));
    for (const [tabId, terminalId] of ownedTerminals.current) {
      if (!live.has(tabId)) {
        ownedTerminals.current.delete(tabId);
        void invoke('kill_terminal', { terminalId }).catch(error => {
          terminalLogger.error('PTY close failed', error as Error);
        });
      }
    }
  }, [tabs]);

  // Create a real PTY backend for every tab that doesn't have one yet
  useEffect(() => {
    const createBackendTerminals = async () => {
      for (const tab of tabs) {
        if (tab.terminalId) {
          ownedTerminals.current.set(tab.id, tab.terminalId);
          continue;
        }
        if (creatingTabs.current.has(tab.id)) continue;    // creation in-flight
        creatingTabs.current.add(tab.id);
        try {
          const shellConfig = SHELL_CONFIGS[tab.shell];
          const terminalId = await invoke<string>('create_terminal', {
            shell: shellConfig.executable,
            args: shellConfig.args,
            cwd: tab.workingDirectory === '~' ? null : tab.workingDirectory,
            env: tab.environmentVars
          });
          if (!mounted.current || !latestTabs.current.some(current => current.id === tab.id)) {
            await invoke('kill_terminal', { terminalId });
            continue;
          }
          ownedTerminals.current.set(tab.id, terminalId);
          terminalLogger.info('PTY created', 'terminal_created', { terminalId, tabId: tab.id });
          dispatch(updateTabTerminalId({ tabId: tab.id, terminalId }));
        } catch (error) {
          terminalLogger.error('PTY creation failed', error as Error, 'terminal_create_failed', { tabId: tab.id });
        } finally {
          creatingTabs.current.delete(tab.id);
        }
      }
    };
    createBackendTerminals();
  }, [tabs, dispatch]);

  const handleCreateTab = useCallback(async (config: {
    shell: ShellType;
    title?: string;
    workingDirectory: string;
    environmentVars?: Record<string, string>;
  }) => {
    try {
      dispatch(createTab(config));
      dispatch(setCreatingTab(false));
    } catch (error) {
      terminalLogger.error('Failed to create new tab', error as Error, 'tab_create_failed', { config });
      dispatch(setCreatingTab(false));
    }
  }, [dispatch]);

  const handleCloseModal = useCallback(() => {
    dispatch(setCreatingTab(false));
  }, [dispatch]);

  return (
    <div className={`flex flex-col h-full bg-[#0d0d0d] ${className}`}>
      {/* Tab bar */}
      <WarpTabBar />

      {/* Active terminal — fills all remaining space */}
      <div style={{ flex: '1 1 0%', minHeight: 0, overflow: 'hidden', display: 'flex', flexDirection: 'column' }}>
        {tabs.map(tab => (
          <div key={tab.id} aria-hidden={tab.id !== activeTab?.id}
            style={{ display: tab.id === activeTab?.id ? 'flex' : 'none', flex: 1, minHeight: 0, flexDirection: 'column' }}>
            <TerminalWithAI tab={tab} />
          </div>
        ))}
        {!activeTab && (
          <div className="flex items-center justify-center h-full text-gray-500">
            <div className="text-center">
              <div className="text-5xl mb-3">🖥️</div>
              <p className="mb-3">No terminal open</p>
              <button
                onClick={() => dispatch(setCreatingTab(true))}
                className="px-4 py-2 bg-blue-600 text-white rounded hover:bg-blue-700 transition-colors text-sm"
              >
                New Tab
              </button>
            </div>
          </div>
        )}
      </div>

      {isCreatingTab && (
        <NewTabModal
          onCreateTab={handleCreateTab}
          onClose={handleCloseModal}
        />
      )}
    </div>
  );
};
