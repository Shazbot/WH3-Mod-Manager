import React, { memo, type ComponentProps, type ReactNode } from "react";
import { useOptionText } from "./text";
import type { OptionText } from "./types";

const helpClassName = "mt-0.5 max-w-prose text-xs text-gray-500 dark:text-gray-400";
const levelClassNames = ["", "ml-6", "ml-12"];

type OptionRowProps = {
  label: ReactNode;
  /** The control the label belongs to; without it the label is plain text. */
  controlId?: string;
  labelId?: string;
  help?: ReactNode;
  /** `<controlId>-help` when left out. */
  helpId?: string;
  /** How far a sub-option is indented under its parent. */
  level?: number;
  disabled?: boolean;
  /** The control. */
  children?: ReactNode;
};

/** One option: label and help on the left, control on the right, wrapping under them in a narrow window. */
export const OptionRow = memo((props: OptionRowProps) => {
  const { label, controlId, labelId, help, level = 0, disabled, children } = props;
  const helpId = props.helpId ?? (controlId && `${controlId}-help`);
  const labelClassName = "block text-sm " + (disabled ? "cursor-not-allowed text-gray-400" : "");

  return (
    <div className={"flex flex-wrap items-start justify-between gap-x-4 gap-y-2 py-2 " + levelClassNames[level]}>
      <div className="min-w-0 flex-1 basis-56">
        {controlId ? (
          <label id={labelId} htmlFor={controlId} className={labelClassName + (disabled ? "" : " cursor-pointer")}>
            {label}
          </label>
        ) : (
          <div id={labelId} className={labelClassName}>
            {label}
          </div>
        )}
        {help && (
          <div id={helpId} className={helpClassName}>
            {help}
          </div>
        )}
      </div>
      {children && <div className="flex max-w-full flex-wrap items-center justify-end gap-2">{children}</div>}
    </div>
  );
});
OptionRow.displayName = "OptionRow";

type CheckboxRowProps = Omit<OptionRowProps, "children" | "controlId"> & {
  id: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  /** Shown left of the checkbox. */
  action?: ReactNode;
};

export const CheckboxRow = memo(({ id, checked, onChange, action, ...row }: CheckboxRowProps) => (
  <OptionRow {...row} controlId={id}>
    {action}
    <input
      type="checkbox"
      id={id}
      aria-describedby={row.help ? (row.helpId ?? `${id}-help`) : undefined}
      aria-disabled={row.disabled ? true : undefined}
      disabled={row.disabled}
      className={row.disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer"}
      checked={checked}
      onChange={(event) => onChange(event.target.checked)}
    />
  </OptionRow>
));
CheckboxRow.displayName = "CheckboxRow";

/** The heading of a section or of a grouped option. */
export const OptionHeading = memo(
  ({ title, titleId, help, helpId }: { title: string; titleId?: string; help?: ReactNode; helpId?: string }) => (
    <>
      <h5 id={titleId} className="text-sm font-semibold">
        {title}
      </h5>
      {help && (
        <div id={helpId} className={helpClassName}>
          {help}
        </div>
      )}
    </>
  ),
);
OptionHeading.displayName = "OptionHeading";

/** The controls under an OptionHeading, joined by a line on the left. */
export const OptionGroup = memo(({ children }: { children: ReactNode }) => (
  <div className="mt-2 border-l-2 border-gray-300 pl-4 dark:border-gray-600">{children}</div>
));
OptionGroup.displayName = "OptionGroup";

const buttonColors = {
  gray: "bg-gray-600 enabled:hover:bg-gray-500",
  purple: "bg-purple-600 enabled:hover:bg-purple-700",
  red: "bg-red-600 enabled:hover:bg-red-700",
};

type OptionButtonProps = ComponentProps<"button"> & { color?: keyof typeof buttonColors };

export const OptionButton = memo(({ color = "gray", className, ...props }: OptionButtonProps) => (
  <button
    type="button"
    {...props}
    className={`rounded-lg px-3 py-1.5 text-sm font-medium text-white focus:outline-hidden focus:ring-2 focus:ring-blue-500 disabled:cursor-not-allowed disabled:opacity-50 ${buttonColors[color]} ${className ?? ""}`}
  />
));
OptionButton.displayName = "OptionButton";

/** Short button texts for rows whose label already says what the action is about. */
export const actionTexts = {
  open: { key: "optionsActionOpen", fallback: "Open" },
  copy: { key: "optionsActionCopy", fallback: "Copy" },
  clean: { key: "optionsActionClean", fallback: "Clean" },
  create: { key: "optionsActionCreate", fallback: "Create" },
  import: { key: "optionsActionImport", fallback: "Import" },
};

type ActionRowProps = {
  id: string;
  label: OptionText;
  help?: ReactNode;
  action: keyof typeof actionTexts;
  level?: number;
  color?: keyof typeof buttonColors;
  disabled?: boolean;
  title?: string;
  onClick: () => void;
};

/** A row with one short button, which screen readers announce together with the row's label. */
export const ActionRow = memo(({ id, label, help, action, level, onClick, ...button }: ActionRowProps) => {
  const text = useOptionText();
  const labelId = `option-${id}-label`;
  const helpId = `option-${id}-help`;
  const buttonId = `option-${id}-button`;

  return (
    <OptionRow label={text(label)} labelId={labelId} help={help} helpId={helpId} level={level}>
      <OptionButton
        {...button}
        id={buttonId}
        aria-labelledby={`${buttonId} ${labelId}`}
        aria-describedby={help ? helpId : undefined}
        onClick={onClick}
      >
        {text(actionTexts[action])}
      </OptionButton>
    </OptionRow>
  );
});
ActionRow.displayName = "ActionRow";

export const modChoiceTexts = {
  enabled: { key: "optionsEnabledMods", fallback: "Enabled mods" },
  all: { key: "optionsAllMods", fallback: "All mods" },
};

type ModChoiceButtonsProps = {
  /** The id of the row label naming the action. */
  labelId: string;
  describedBy?: string;
  color?: keyof typeof buttonColors;
  disabled?: boolean;
  onRun: (isAllMods: boolean) => void;
};

/** An action on either the enabled mods or all of them. Shift-clicking "Enabled mods" also takes all of them. */
export const ModChoiceButtons = memo(({ labelId, describedBy, color, disabled, onRun }: ModChoiceButtonsProps) => {
  const text = useOptionText();

  return (
    <div role="group" aria-labelledby={labelId} className="flex flex-wrap gap-2">
      <OptionButton
        color={color}
        disabled={disabled}
        aria-describedby={describedBy}
        onClick={(event) => onRun(event.shiftKey)}
      >
        {text(modChoiceTexts.enabled)}
      </OptionButton>
      <OptionButton color={color} disabled={disabled} aria-describedby={describedBy} onClick={() => onRun(true)}>
        {text(modChoiceTexts.all)}
      </OptionButton>
    </div>
  );
});
ModChoiceButtons.displayName = "ModChoiceButtons";
