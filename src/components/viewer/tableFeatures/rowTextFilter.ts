/** The "Filter all columns" box: what its text means, and which rows match it. */

export interface RowFilterTerm {
  /** Lower case. */
  text: string;
  isExcluded: boolean;
  /** Indexes of the columns to look in; every column when absent. */
  columns?: number[];
}

interface Token {
  text: string;
  isExcluded: boolean;
  /** Position in `text` of the first colon outside quotes. */
  colon: number;
}

/** Splits at spaces outside quotes. A quote that is never closed runs to the end, as it does while typing. */
const tokenize = (input: string): Token[] => {
  const tokens: Token[] = [];
  let text = "";
  let colon = -1;
  let isExcluded = false;
  let isQuoted = false;
  let isStarted = false;
  const finish = () => {
    if (isStarted) tokens.push({ text, isExcluded, colon });
    text = "";
    colon = -1;
    isExcluded = false;
    isStarted = false;
  };

  for (const char of input) {
    if (char === '"') {
      isQuoted = !isQuoted;
      isStarted = true;
    } else if (!isQuoted && /\s/.test(char)) {
      finish();
    } else if (char === "-" && !isStarted) {
      isExcluded = true;
      isStarted = true;
    } else {
      if (char === ":" && !isQuoted && colon === -1) colon = text.length;
      text += char;
      isStarted = true;
    }
  }
  finish();
  return tokens;
};

const toColumnText = (name: string): string => name.toLowerCase().replaceAll("_", " ");

/**
 * Terms are separated by spaces and all of them have to match. Quotes keep a phrase together, `column:term` looks only
 * in columns whose name contains `column`, and a leading `-` excludes. A term that is still being typed (`-`, `cost:`)
 * says nothing about the rows yet and is left out.
 */
export const parseRowFilter = (input: string, columnNames: string[]): RowFilterTerm[] => {
  const names = columnNames.map(toColumnText);
  return tokenize(input).flatMap(({ text, isExcluded, colon }): RowFilterTerm[] => {
    if (colon > 0) {
      const wanted = toColumnText(text.slice(0, colon));
      const columns = names.flatMap((name, index) => (name.includes(wanted) ? [index] : []));
      if (columns.length > 0) {
        const value = text.slice(colon + 1).toLowerCase();
        return value ? [{ text: value, isExcluded, columns }] : [];
      }
    }
    return text ? [{ text: text.toLowerCase(), isExcluded }] : [];
  });
};

export interface RowFilterMatches {
  /** 1 for each row that matches. */
  rows: Uint8Array;
  count: number;
}

/** Goes column by column, and only over the rows still undecided: tables reach millions of cells. */
export const matchRows = (
  terms: RowFilterTerm[],
  lowerCaseColumnValues: string[][],
  rowCount: number,
): RowFilterMatches => {
  let remaining = Array.from({ length: rowCount }, (_value, row) => row);
  for (const term of terms) {
    const columns = term.columns ?? lowerCaseColumnValues.map((_values, index) => index);
    const found = new Uint8Array(rowCount);
    let undecided = remaining;
    for (const column of columns) {
      const values = lowerCaseColumnValues[column];
      if (!values || undecided.length === 0) continue;
      const missing: number[] = [];
      for (const row of undecided) {
        if (values[row]?.includes(term.text)) found[row] = 1;
        else missing.push(row);
      }
      undecided = missing;
    }
    remaining = term.isExcluded ? undecided : remaining.filter((row) => found[row] === 1);
  }

  const rows = new Uint8Array(rowCount);
  for (const row of remaining) rows[row] = 1;
  return { rows, count: remaining.length };
};
