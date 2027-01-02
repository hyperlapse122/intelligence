// Prints what each TypeScript, JavaScript and tsconfig file uses, one JSON line per use.
// Input: {root, files, packages} as JSON. `packages` maps workspace package names to folders.
import { existsSync, readFileSync } from "node:fs";
import { builtinModules } from "node:module";
import { dirname, join, resolve } from "node:path";
import ts from "typescript";

const { root, files, packages } = JSON.parse(readFileSync(0, "utf8"));
const print = (source, fields) => console.log(JSON.stringify({ source, ...fields }));
const use = (source, target, how) => print(source, { target, how });
const defaults = {
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  allowJs: true,
  resolveJsonModule: true,
};

const configs = files.filter(file => /(^|\/)[jt]sconfig[^/]*\.json$/.test(file)).map(file => {
  const path = join(root, file);
  const source = ts.readJsonConfigFile(path, ts.sys.readFile);
  const config = ts.parseJsonSourceFileConfigFileContent(source, ts.sys, dirname(path), undefined, path);
  for (const error of config.errors) {
    // 18002 and 18003: a config that only holds references or has no files yet.
    if (error.code !== 18002 && error.code !== 18003)
      print(file, { error: ts.flattenDiagnosticMessageText(error.messageText, " ") });
  }
  for (const name of source.extendedSourceFiles ?? []) use(file, name, "extends");
  for (const name of config.fileNames) use(file, name, "include");
  for (const reference of config.projectReferences ?? []) use(file, reference.path, "reference");
  return { folder: dirname(path), names: new Set(config.fileNames), options: config.options };
});

// A file can belong to several configs, such as one for the app and one for its tests.
function optionsFor(path) {
  const including = configs.filter(config => config.names.has(path));
  if (including.length) return including.map(config => config.options);
  const near = configs.filter(config => path.startsWith(config.folder + "/"))
    .sort((a, b) => b.folder.length - a.folder.length)[0];
  return [near?.options ?? defaults];
}

function declares(path, name) {
  for (let folder = dirname(path); ; folder = dirname(folder)) {
    const manifest = join(folder, "package.json");
    if (existsSync(manifest)) {
      const data = JSON.parse(readFileSync(manifest, "utf8"));
      const lists = [data.dependencies, data.devDependencies, data.peerDependencies, data.optionalDependencies];
      if (data.name === name || lists.some(list => list && name in list)) return true;
    }
    if (folder === root || folder === dirname(folder)) return false;
  }
}

function specifiers(source) {
  const found = source.referencedFiles.map(file => ["./" + file.fileName, "reference path"]);
  const isMeta = (node, name) => node && ts.isMetaProperty(node.expression ?? node) && node.name?.text === name;
  const text = node => node && ts.isStringLiteralLike(node) ? node.text : undefined;
  const visit = node => {
    if (ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) found.push([text(node.moduleSpecifier), "import"]);
    else if (ts.isExternalModuleReference(node)) found.push([text(node.expression), "import"]);
    else if (ts.isImportTypeNode(node)) found.push([text(node.argument.literal), "import"]);
    else if (ts.isCallExpression(node)) {
      const callee = node.expression;
      if (callee.kind === ts.SyntaxKind.ImportKeyword || callee.getText(source) === "require")
        found.push([text(node.arguments[0]), "import"]);
      else if (isMeta(callee, "glob")) {
        const list = node.arguments[0];
        for (const item of list && ts.isArrayLiteralExpression(list) ? list.elements : [list])
          found.push([text(item)?.replace(/^!/, "").replace(/[*{[?].*/, ""), "import.meta.glob"]);
      }
    } else if (ts.isNewExpression(node) && node.expression.getText(source) === "URL" && isMeta(node.arguments?.[1], "url")) {
      const path = text(node.arguments[0]);
      if (path && !/^[a-z]+:/.test(path)) found.push(["./" + path, "URL"]);
    }
    ts.forEachChild(node, visit);
  };
  visit(source);
  return found.filter(([name]) => name);
}

for (const file of files.filter(name => /\.[cm]?[jt]sx?$/.test(name))) {
  const path = join(root, file);
  const source = ts.createSourceFile(path, readFileSync(path, "utf8"), ts.ScriptTarget.Latest, true);
  for (const [name, how] of specifiers(source)) {
    for (const options of optionsFor(path)) {
      const target = ts.resolveModuleName(name, path, options, ts.sys).resolvedModule?.resolvedFileName;
      if (target) {
        if (!target.includes("/node_modules/")) use(file, target, `${how} "${name}"`);
        continue;
      }
      if (/^\.{0,2}\//.test(name)) {
        // Styles, images and generated files. Vite reads /x from its root folder.
        if (!name.startsWith("/")) use(file, resolve(dirname(path), name.replace(/[?#].*/, "")), `${how} "${name}"`);
        continue;
      }
      const bare = name.split("/").slice(0, name.startsWith("@") ? 2 : 1).join("/");
      if (bare in packages) use(file, join(root, packages[bare]), `${how} "${name}"`);
      else if (!/^[a-z]+:/.test(name) && !builtinModules.includes(bare) && !declares(path, bare))
        print(file, { error: `cannot resolve "${name}". Declare the package or add the alias to tsconfig.json` });
    }
  }
}
