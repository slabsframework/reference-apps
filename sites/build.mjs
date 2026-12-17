import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { Marked } from "marked";

const output = process.argv[2];
if (!output) throw new Error("Usage: node sites/build.mjs OUTPUT_DIRECTORY");

const source = path => new URL(path, import.meta.url);
const repository = "https://github.com/slabsframework/reference-apps/blob/main/beacon/";
const contents = [];
let title;

const markdown = new Marked({
  walkTokens(token) {
    if (token.type === "link" && !token.href.startsWith("#")) {
      token.href = new URL(token.href, repository).href;
    }
  },
  renderer: {
    table({ header, rows }) {
      // Repeat the column names beside each value when rows stack on narrow screens.
      const labels = header.map(cell => this.parser.parseInline(cell.tokens));
      const headings = labels.map(label => `<th scope="col">${label}</th>`).join("");
      const body = rows.map(row => {
        const cells = row.map((cell, i) =>
          `<td><span aria-hidden="true">${labels[i]}</span>${this.parser.parseInline(cell.tokens)}</td>`);
        return `<tr>${cells.join("")}</tr>`;
      });
      return `<table><thead><tr>${headings}</tr></thead><tbody>${body.join("\n")}</tbody></table>`;
    },
    heading({ tokens, text, depth }) {
      const label = this.parser.parseInline(tokens);
      if (depth === 1) {
        title = label;
        return ""; // The page header contains the document title.
      }
      const id = text.toLowerCase().replace(/[^a-z0-9_ -]/g, "").replace(/ +/g, "-");
      contents.push(`<a class="level-${depth}" href="#${id}">${label}</a>`);
      return `<h${depth} id="${id}"><a href="#${id}">${label}</a></h${depth}>\n`;
    },
  },
});

const article = markdown.parse(readFileSync(source("../beacon/DEPLOY.md"), "utf8"));
if (!title || !contents.length) throw new Error("Missing deployment guide headings");
const template = readFileSync(source("deploy.html"), "utf8");
const page = template
  .replaceAll("{{title}}", () => title)
  .replaceAll("{{contents}}", () => contents.join("\n"))
  .replace("{{article}}", () => article);

cpSync(source("beacon"), output, { recursive: true });
mkdirSync(join(output, "deploy"), { recursive: true });
writeFileSync(join(output, "deploy/index.html"), page);
