// Raw OpenType bytes for the Rust title renderer. Decode only the faces
// used by this project. Callers must not mutate or transfer the shared data.
globalThis.FilmFonts = class FilmFonts {
  static #regular = { base64: "__FONT_REGULAR__" };
  static #bold = { base64: "__FONT_BOLD__" };
  static #mono = { base64: "__FONT_MONO__" };

  static #face(name, weight) {
    switch (name) {
      case "system":
        switch (weight) {
          case "light":
          case "regular":
          case "medium":
            return FilmFonts.#regular;
          case "semibold":
          case "bold":
            return FilmFonts.#bold;
          default:
            throw Error("Unknown system font weight.");
        }
      case "tabular":
      case "mono":
        if (weight !== "regular") throw Error("Mono and tabular require regular weight.");
        return name === "mono" ? FilmFonts.#mono : FilmFonts.#regular;
      case "DejaVuSans.ttf":
        return FilmFonts.#regular;
      case "DejaVuSans-Bold.ttf":
        return FilmFonts.#bold;
      case "DejaVuSansMono.ttf":
        return FilmFonts.#mono;
      default:
        throw Error("Unknown bundled font.");
    }
  }

  static bundled(name = "system", weight = "regular") {
    const face = FilmFonts.#face(name, weight);
    if (!face.bytes) {
      if (Uint8Array.fromBase64) {
        face.bytes = Uint8Array.fromBase64(face.base64);
      } else {
        const raw = atob(face.base64);
        const bytes = new Uint8Array(raw.length);
        for (let i = 0; i < bytes.length; i++) bytes[i] = raw.charCodeAt(i);
        face.bytes = bytes;
      }
    }
    return face.bytes;
  }

  // Freeze symbolic faces in portable native exports. Plain JSON keeps its
  // symbolic family so it remains usable without extracting any files.
  static embed(spec, input) {
    const { font = "system", weight = "regular" } = spec;
    if (!["system", "mono", "tabular"].includes(font)) return spec;
    const face = FilmFonts.#face(font, weight);
    const file =
      face === FilmFonts.#bold
        ? "DejaVuSans-Bold.ttf"
        : face === FilmFonts.#mono
          ? "DejaVuSansMono.ttf"
          : "DejaVuSans.ttf";
    const result = { ...spec, font: input(file, FilmFonts.bundled(font, weight)) };
    delete result.weight;
    input(
      "DejaVu-LICENSE.txt",
      (FilmFonts.#license ??= Uint8Array.from(atob("__FONT_LICENSE__"), (c) => c.charCodeAt(0))),
    );
    return result;
  }
  static #license;
};
