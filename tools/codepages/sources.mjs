// Authoritative mapping data used to generate the utilify-codepages tables.
//
// Every source is pinned: unicode.org MAPPINGS files are frozen (dated in
// their headers), ICU data is pinned to a commit of unicode-org/icu-data, and
// WHATWG indexes carry an "Identifier" (SHA-256) in their header that the
// generator records. `fetch.mjs` stores SHA-256 digests in `sources.lock.json`
// and refuses to continue when a download no longer matches.

export const UNICODE_MAPPINGS = "https://unicode.org/Public/MAPPINGS/";
export const ICU_DATA_COMMIT = "8d9eb3e27e79f59dd76e278e58d68b4668835027"; // 2024-09-09
export const ICU_UCM = `https://raw.githubusercontent.com/unicode-org/icu-data/${ICU_DATA_COMMIT}/charset/data/ucm/`;
export const WHATWG = "https://encoding.spec.whatwg.org/";
export const UCD = "https://www.unicode.org/Public/16.0.0/ucd/";
export const IANA_CHARSETS = "https://www.iana.org/assignments/character-sets/character-sets-1.csv";

export const LICENSES = {
  ucd: {
    name: "Unicode Character Database 16.0.0, Unicode License v3 (https://www.unicode.org/license.txt)",
    spdx: "Unicode-3.0",
  },
  "unicode-mappings": {
    name: "Unicode, Inc. Terms of Use for the MAPPINGS data files (see https://www.unicode.org/copyright.html; Unicode License v3)",
    spdx: "Unicode-3.0",
  },
  "icu-data": {
    name: "Unicode License v3 (unicode-org/icu-data LICENSE)",
    spdx: "Unicode-3.0",
  },
  // https://github.com/whatwg/encoding/blob/main/LICENSE: the Standard is
  // CC BY 4.0, but "to the extent portions of it are incorporated into
  // source code, such portions in the source code are licensed under the
  // BSD 3-Clause License instead". The generated tables are such portions.
  iana: {
    name: "IANA Character Sets registry; IANA protocol registries are dedicated to the public domain (CC0 1.0), see https://www.iana.org/help/licensing-terms",
    spdx: "CC0-1.0",
  },
  whatwg: {
    name: "WHATWG Encoding Standard indexes, Copyright (c) WHATWG (Apple, Google, Mozilla, Microsoft); as incorporated into source code, BSD 3-Clause License (the Standard itself: CC BY 4.0), see https://github.com/whatwg/encoding/blob/main/LICENSE and NOTICE",
    spdx: "BSD-3-Clause",
  },
};

const um = (path) => ({ url: UNICODE_MAPPINGS + path, license: "unicode-mappings", file: "unicode/" + path });
const icu = (name) => ({ url: ICU_UCM + name, license: "icu-data", file: "icu/" + name });
const wg = (name) => ({ url: WHATWG + name, license: "whatwg", file: "whatwg/" + name });

const WIN = [874, 932, 936, 949, 950, 1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258];
const PC = [437, 737, 775, 850, 852, 855, 857, 860, 861, 862, 863, 864, 865, 866, 869, 874];
const EBC = ["037", 500, 875, 1026];
const MSMAC = ["CYRILLIC", "GREEK", "ICELAND", "LATIN2", "ROMAN", "TURKISH"];
const APPLE = ["ROMAN", "GREEK", "CYRILLIC", "CENTEURO", "ICELAND", "TURKISH", "CROATIAN", "ROMANIAN", "DEVANAGA", "GUJARATI"];
const ISO = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 14, 15, 16];
const ICU_WINDOWS = [
  10000, 10001, 10002, 10003, 10004, 10005, 10006, 10007, 10008, 10010, 10017, 10021, 10029, 10079, 10081, 10082,
  1026, 1047, 1140, 1141, 1142, 1143, 1144, 1145, 1146, 1147, 1148, 1149, 1250, 1251, 1252, 1253, 1254, 1255, 1256,
  1257, 1258, 1361, 20000, 20001, 20002, 20003, 20004, 20005, 20105, 20106, 20107, 20108, 20127, 20261, 20269, 20273,
  20277, 20278, 20280, 20284, 20285, 20290, 20297, 20420, 20423, 20424, 20833, 20838, 20866, 20871, 20880, 20905, 20924,
  20932, 20936, 20949, 21025, 21027, 21866, 28591, 28592, 28593, 28594, 28595, 28596, 28597, 28598, 28599, 28605, 37,
  38598, 437, 500, 51936, 51949, 708, 720, 737, 775, 850, 852, 855, 857, 858, 860, 861, 862, 863, 864, 865, 866, 869,
  870, 874, 875, 932, 936, 949, 950,
];

export const SOURCES = [
  ...WIN.map((n) => um(`VENDORS/MICSFT/WINDOWS/CP${n}.TXT`)),
  ...PC.map((n) => um(`VENDORS/MICSFT/PC/CP${n}.TXT`)),
  ...EBC.map((n) => um(`VENDORS/MICSFT/EBCDIC/CP${n}.TXT`)),
  ...MSMAC.map((n) => um(`VENDORS/MICSFT/MAC/${n}.TXT`)),
  ...APPLE.map((n) => um(`VENDORS/APPLE/${n}.TXT`)),
  ...ISO.map((n) => um(`ISO8859/8859-${n}.TXT`)),
  um("VENDORS/MISC/KOI8-R.TXT"),
  um("VENDORS/MISC/KOI8-U.TXT"),
  um("VENDORS/MISC/ATARIST.TXT"),
  ...ICU_WINDOWS.map((n) => icu(`windows-${n}-2000.ucm`)),
  icu("windows-28603-vista.ucm"),
  icu("windows-51932-2006.ucm"),
  icu("ibm-808_P100-1999.ucm"),
  icu("ibm-872_P100-1999.ucm"),
  icu("ibm-1010_P100-1995.ucm"),
  icu("ibm-1132_P100-1998.ucm"),
  icu("ibm-1133_P100-1997.ucm"),
  icu("ibm-895_P100-1995.ucm"),
  icu("LICENSE"),
  { url: UCD + "UnicodeData.txt", license: "ucd", file: "ucd/UnicodeData.txt" },
  wg("index-jis0208.txt"),
  wg("index-iso-2022-jp-katakana.txt"),
  wg("index-gb18030.txt"),
  wg("index-gb18030-ranges.txt"),
  { url: IANA_CHARSETS, license: "iana", file: "iana/character-sets-1.csv" },
];
// The ICU LICENSE lives at the repository root, not under charset/data/ucm.
SOURCES.find((s) => s.file === "icu/LICENSE").url =
  `https://raw.githubusercontent.com/unicode-org/icu-data/${ICU_DATA_COMMIT}/LICENSE`;
