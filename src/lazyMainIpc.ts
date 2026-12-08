export interface MainIpcHandlerRegistry {
  removeHandler(channel: string): void;
  handle(channel: string, handler: (event: unknown, ...args: any[]) => unknown): void;
}

/** Installs a waiting main-process delegate so an async adapter import cannot expose an older handler. */
export const registerLazyMainIpcDelegates = <T>(
  ipcMain: MainIpcHandlerRegistry,
  channels: readonly string[],
  adapterReady: Promise<T>,
  invoke: (adapter: T, channel: string, event: unknown, ...args: any[]) => unknown,
) => {
  for (const channel of channels) {
    ipcMain.removeHandler(channel);
    ipcMain.handle(channel, (event, ...args) => adapterReady.then((adapter) => invoke(adapter, channel, event, ...args)));
  }
};
