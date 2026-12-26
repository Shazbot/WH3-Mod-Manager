import type { HelperColors, SelectColors, SelectSizes } from "../FormControls";
import type { ModalPositions, ModalSizes } from "../Modal";
import type { SpinnerColors, SpinnerSizes } from "../Spinner";
import type { TabStyleItem, TabStyles } from "../Tab";

export interface FlowbiteTheme extends Record<string, unknown> {
  formControls: {
    helperText: {
      base: string;
      colors: HelperColors;
    };
    select: {
      base: string;
      addon: string;
      field: {
        base: string;
        icon: {
          base: string;
          svg: string;
        };
        select: {
          base: string;
          withIcon: FlowbiteBoolean;
          withAddon: FlowbiteBoolean;
          withShadow: FlowbiteBoolean;
          sizes: SelectSizes;
          colors: SelectColors;
        };
      };
    };
  };
  modal: {
    base: string;
    show: FlowbiteBoolean;
    content: {
      base: string;
      inner: string;
    };
    body: {
      base: string;
      popup: string;
    };
    header: {
      base: string;
      popup: string;
      title: string;
      close: {
        base: string;
        icon: string;
      };
    };
    footer: {
      base: string;
      popup: string;
    };
    sizes: ModalSizes;
    positions: ModalPositions;
  };
  spinner: {
    base: string;
    color: SpinnerColors;
    light: {
      off: {
        base: string;
        color: SpinnerColors;
      };
      on: {
        base: string;
        color: SpinnerColors;
      };
    };
    size: SpinnerSizes;
  };
  tab: {
    base: string;
    tablist: {
      base: string;
      styles: TabStyles;
      tabitem: {
        base: string;
        styles: TabStyleItem<TabStyles>;
        icon: string;
      };
    };
    tabpanel: string;
  };
}

export interface FlowbiteBoolean {
  off: string;
  on: string;
}

export interface FlowbiteStateColors {
  info: string;
  failure: string;
  success: string;
  warning: string;
}

export interface FlowbiteColors extends FlowbiteStateColors {
  [key: string]: string;
  blue: string;
  cyan: string;
  dark: string;
  gray: string;
  green: string;
  indigo: string;
  light: string;
  lime: string;
  pink: string;
  purple: string;
  red: string;
  teal: string;
  yellow: string;
}

export interface FlowbitePositions {
  "bottom-left": string;
  "bottom-right": string;
  "bottom-center": string;
  "top-left": string;
  "top-center": string;
  "top-right": string;
  "center-left": string;
  center: string;
  "center-right": string;
}

export interface FlowbiteSizes {
  xs: string;
  sm: string;
  md: string;
  lg: string;
  xl: string;
  "2xl": string;
  "3xl": string;
  "4xl": string;
  "5xl": string;
  "6xl": string;
  "7xl": string;
}
