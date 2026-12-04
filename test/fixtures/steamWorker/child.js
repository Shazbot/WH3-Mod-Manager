const mode = process.argv[2];

if (mode === "hold") {
  process.stdout.write('{"msg":"ready"}\n');
  setTimeout(() => process.exit(0), 30_000);
} else if (mode === "spawn-error") {
  process.exitCode = 0;
} else {
  process.stdout.write('{"msg":["split');
  setImmediate(() => {
    process.stdout.write('","line"]}\nnot-json\n{"msg":{"type":"finished"}}\n{"msg":"final-without-newline"}');
    process.exitCode = mode === "nonzero" ? 7 : 0;
  });
}
