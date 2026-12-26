/**
 * A config as the backend sends it, from the fields a test cares about. Fields a test leaves out stay missing, like in
 * a config an older version saved.
 */
export const configWith = (fields: Partial<AppState> | Partial<ConfigForRenderer>): ConfigForRenderer =>
  ({ modUserData: {}, ...fields }) as unknown as ConfigForRenderer;
