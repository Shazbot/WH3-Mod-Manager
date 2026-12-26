import { createContext, useContext } from "react";
import defaultTheme from "../../theme/default";
import type { FlowbiteTheme } from "./FlowbiteTheme";

interface ThemeContextProps {
  theme: FlowbiteTheme;
}

export const ThemeContext = createContext<ThemeContextProps>({
  theme: defaultTheme,
});

export function useTheme(): ThemeContextProps {
  return useContext(ThemeContext);
}
