import React, { memo, useState } from "react";
import Select, { type GroupBase, type Props } from "react-select";
import selectStyle from "../../styles/selectStyle";

type OptionType = { value: string; label: string };

const styles = {
  ...selectStyle,
  // Above the options window, which is a z-50 modal.
  menuPortal: (base: object) => ({ ...base, zIndex: 60 }),
};

/**
 * A React Select whose menu is not clipped by the scrolling pane, and whose Escape closes only the menu.
 */
const OptionsSelect = memo((props: Props<OptionType, false, GroupBase<OptionType>>) => {
  const [isMenuOpen, setIsMenuOpen] = useState(false);

  return (
    <Select
      {...props}
      styles={styles}
      menuPortalTarget={document.body}
      menuPosition="fixed"
      menuPlacement="auto"
      onMenuOpen={() => setIsMenuOpen(true)}
      onMenuClose={() => setIsMenuOpen(false)}
      onKeyDown={(event) => {
        if (event.key === "Escape" && isMenuOpen) event.stopPropagation();
      }}
    />
  );
});
OptionsSelect.displayName = "OptionsSelect";

export default OptionsSelect;
