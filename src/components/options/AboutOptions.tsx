import { Tooltip } from "flowbite-react";
import React, { memo } from "react";
import type { IconType } from "react-icons";
import { FaGithub, FaPatreon, FaPaypal, FaSteam } from "react-icons/fa";
import appPackage from "../../../package.json";
import { useOptionText } from "./text";
import type { OptionDefinition } from "./types";

const TEXT = {
  about: { key: "about" },
  byAuthor: { key: "byAuthor" },
  coffee: { key: "coffee" },
};

type AboutLink = { name: string; url: string; Icon: IconType };

const projectLinks: AboutLink[] = [
  { name: "Steam", url: "https://steamcommunity.com/sharedfiles/filedetails/?id=2845454582", Icon: FaSteam },
  { name: "GitHub", url: "https://github.com/Shazbot/WH3-Mod-Manager", Icon: FaGithub },
];
const supportLinks: AboutLink[] = [
  { name: "Patreon", url: "https://www.patreon.com/propjoe", Icon: FaPatreon },
  { name: "PayPal", url: "https://paypal.me/propjoe123", Icon: FaPaypal },
];

const IconLinks = memo(({ links }: { links: AboutLink[] }) => (
  <div className="flex gap-x-4">
    {links.map(({ name, url, Icon }) => (
      <Tooltip key={name} style="light" content={<p>{url}</p>}>
        <a
          href={url}
          target="_blank"
          aria-label={name}
          className="block rounded focus:outline-hidden focus-visible:ring-2 focus-visible:ring-blue-500"
        >
          <Icon aria-hidden size="3rem" />
        </a>
      </Tooltip>
    ))}
  </div>
));

const AboutOption = memo(() => {
  const text = useOptionText();

  return (
    <div className="flex flex-col items-center gap-6 py-4 text-center dark:text-gray-300">
      <h4 className="text-2xl font-bold dark:text-gray-100">Warhammer 3 Mod Manager</h4>
      <p className="-my-2 text-xl font-semibold dark:text-gray-200">{`Version ${appPackage.version}`}</p>
      <p className="text-xl font-semibold dark:text-gray-200">{text(TEXT.byAuthor)}</p>
      <IconLinks links={projectLinks} />
      <div className="w-3/4 border-t border-gray-300 dark:border-gray-600" />
      <p className="font-medium">{text(TEXT.coffee)}</p>
      <IconLinks links={supportLinks} />
    </div>
  );
});

export const aboutOptions: OptionDefinition[] = [
  {
    id: "about",
    category: "about",
    label: TEXT.about,
    help: [
      TEXT.byAuthor,
      TEXT.coffee,
      ...["Version", ...[...projectLinks, ...supportLinks].map((link) => link.name)].map((fallback) => ({
        key: "",
        fallback,
      })),
    ],
    Component: AboutOption,
  },
];
