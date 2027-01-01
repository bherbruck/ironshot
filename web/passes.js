// The Rust job owns a snapshot, independent of the current player. Each
// awaited band includes complete scanlines, with the header on the first.
// Blob parts let the browser move large files out of the JS heap as we go.
async function lightPassFile(job, height, current, report) {
  const parts = [];
  let row = 0;
  try {
    report(row);
    while (row < height && current()) {
      const bytes = await job.next_band();
      if (!current()) return;
      const next = job.rows_written();
      if (!bytes.length || next <= row || next > height) throw Error("Incomplete lighting band.");
      parts.push(new Blob([bytes]));
      row = next;
      report(row);
    }
    if (current()) return new Blob(parts, { type: "image/x-exr" });
  } finally {
    job.free();
  }
}
