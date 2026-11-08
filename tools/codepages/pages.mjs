// The supported code pages (looked up by Windows code page number), with the
// authoritative source of each page's strict mapping. Only pages with a
// published mapping table or an algorithmic specification are listed.
//
// source kinds:
//   { um: path }            unicode.org/Public/MAPPINGS file
//   { ucm: file }           ICU icu-data charset/data/ucm file (|0 and |3 entries)
//   { prefer: file }        ICU ucm consulted only for which duplicate code is the
//                           preferred encoding (its |3 entries are decode-only)
//   { algo: name }          algorithmic, implemented in Rust from the spec
//
// family = cargo feature. base = page whose table this one is stored as a
// delta against (same byte positions); a storage detail only.

const P = (cp, name, family, source, extra = {}) => ({ cp, name, family, source, ...extra });
const um = (path, prefer) => ({ um: path, ...(prefer ? { prefer } : {}) });
const ucm = (file) => ({ ucm: file });
const win = (n) => ucm(`windows-${n}-2000.ucm`);

export const PAGES = [
  P(65001, "UTF-8", "utf", { algo: "utf8" }),
  P(65000, "UTF-7", "utf", { algo: "utf7" }),
  P(1200, "UTF-16LE", "utf", { algo: "utf16le" }),
  P(1201, "UTF-16BE", "utf", { algo: "utf16be" }),
  P(12000, "UTF-32LE", "utf", { algo: "utf32le" }),
  P(12001, "UTF-32BE", "utf", { algo: "utf32be" }),
  P(20127, "US-ASCII", "utf", { algo: "ascii" }),

  P(500, "IBM EBCDIC International", "ebcdic", um("VENDORS/MICSFT/EBCDIC/CP500.TXT")),
  P(37, "IBM EBCDIC US-Canada", "ebcdic", um("VENDORS/MICSFT/EBCDIC/CP037.TXT")),
  P(870, "IBM EBCDIC Multilingual/ROECE (Latin 2)", "ebcdic", win(870)),
  P(875, "IBM EBCDIC Greek Modern", "ebcdic", um("VENDORS/MICSFT/EBCDIC/CP875.TXT")),
  P(1010, "IBM EBCDIC French", "ebcdic", ucm("ibm-1010_P100-1995.ucm")),
  P(1026, "IBM EBCDIC Turkish (Latin 5)", "ebcdic", um("VENDORS/MICSFT/EBCDIC/CP1026.TXT")),
  P(1047, "IBM EBCDIC Latin 1/Open System", "ebcdic", win(1047)),
  P(1132, "IBM EBCDIC Lao", "ebcdic", ucm("ibm-1132_P100-1998.ucm")),
  ...[1140, 1141, 1142, 1143, 1144, 1145, 1146, 1147, 1148, 1149].map((n) => P(n, null, "ebcdic", win(n))),
  ...[20273, 20277, 20278, 20280, 20284, 20285, 20290, 20297, 20420, 20423, 20424, 20833, 20838, 20871, 20880, 20905,
    20924, 21025].map((n) => P(n, null, "ebcdic", win(n))),

  ...[437, 737, 775, 850, 852, 855, 857, 860, 861, 862, 863, 864, 865, 866, 869].map((n) =>
    P(n, null, "oem", um(`VENDORS/MICSFT/PC/CP${n}.TXT`)),
  ),
  // IBM's PC tables swap 0x1A/0x1C/0x7F (IBM PC control convention); every
  // Microsoft OEM page maps them to themselves, and so do these (pcControls).
  P(808, "OEM Russian; Cyrillic + Euro symbol", "oem", ucm("ibm-808_P100-1999.ucm"), { pcControls: true }),
  P(858, "OEM Multilingual Latin 1 + Euro symbol", "oem", win(858)),
  P(872, "OEM Cyrillic (primarily Russian) + Euro Symbol", "oem", ucm("ibm-872_P100-1999.ucm"), { pcControls: true }),
  P(720, "Arabic (Transparent ASMO); Arabic (DOS)", "oem", win(720)),

  P(874, "Windows-874 Thai", "windows", um("VENDORS/MICSFT/WINDOWS/CP874.TXT")),
  ...[1250, 1251, 1252, 1253, 1254, 1255, 1256, 1257, 1258].map((n) =>
    P(n, null, "windows", um(`VENDORS/MICSFT/WINDOWS/CP${n}.TXT`)),
  ),

  ...[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11].map((k) => P(28590 + k, null, "iso8859", um(`ISO8859/8859-${k}.TXT`))),
  ...[13, 14, 15, 16].map((k) => P(28590 + k, null, "iso8859", um(`ISO8859/8859-${k}.TXT`))),
  P(38598, "ISO 8859-8 Hebrew (ISO-Logical)", "iso8859", um("ISO8859/8859-8.TXT")),

  P(50220, "ISO 2022 JIS Japanese with no halfwidth Katakana", "cjk", { algo: "iso2022jp" }),
  P(50221, "ISO 2022 JIS Japanese with halfwidth Katakana", "cjk", { algo: "iso2022jp" }),
  P(50222, "ISO 2022 Japanese JIS X 0201-1989 (1 byte Kana-SO/SI)", "cjk", { algo: "iso2022jp" }),
  P(50225, "ISO 2022 Korean", "cjk", { algo: "iso2022kr" }),
  P(50227, "ISO 2022 Simplified Chinese", "cjk", { algo: "iso2022cn" }),
  P(52936, "HZ-GB2312 Simplified Chinese", "cjk", { algo: "hz" }),
  P(54936, "Simplified Chinese GB18030", "cjk", { algo: "gb18030" }, { base: 936 }),
  P(932, "Japanese Shift-JIS", "cjk", um("VENDORS/MICSFT/WINDOWS/CP932.TXT", "windows-932-2000.ucm")),
  P(936, "Simplified Chinese GBK", "cjk", um("VENDORS/MICSFT/WINDOWS/CP936.TXT", "windows-936-2000.ucm")),
  P(949, "Korean", "cjk", um("VENDORS/MICSFT/WINDOWS/CP949.TXT", "windows-949-2000.ucm")),
  P(950, "Traditional Chinese Big5", "cjk", um("VENDORS/MICSFT/WINDOWS/CP950.TXT", "windows-950-2000.ucm")),
  P(1361, "Korean (Johab)", "cjk", win(1361)),
  // 20932 carries JIS X 0212 in Windows' own two-byte layout (lead
  // 0xA1-0xFE, trail 0x21-0x7E), all in its table.
  ...[20000, 20001, 20003, 20004, 20005, 20932].map((n) => P(n, null, "cjk", win(n))),
  P(20002, null, "cjk", win(20002), { base: 950 }),
  P(20936, null, "cjk", win(20936), { base: 936 }),
  P(20949, null, "cjk", win(20949), { base: 949 }),
  // EUC-JP as Windows implements it: two-byte JIS X 0208 and SS2
  // katakana only; the IANA CP51932 registration states it does not support
  // JIS X 0212 (0x8F sequences are rejected; 20932 has JIS X 0212 in
  // Windows' own two-byte layout). Windows' converter also reverse-maps 4766
  // pairs outside the EUC-JP code structure (Shift_JIS-range trail bytes
  // 0x40-0xA0 such as D4 53, and 8E FD / 8E FE to private use); EUC-JP
  // allows only 0xA1-0xFE after a JIS X 0208 lead and 0xA1-0xDF after SS2
  // (0x8E), so those |3 entries are dropped (eucTrails).
  P(51932, "EUC Japanese", "cjk", ucm("windows-51932-2006.ucm"), { base: 20932, eucTrails: true }),
  P(51936, "EUC Simplified Chinese", "cjk", win(51936), { base: 936 }),
  P(51949, "EUC Korean", "cjk", win(51949), { base: 949 }),

  ...[57002, 57003, 57004, 57005, 57006, 57007, 57008, 57009, 57010, 57011].map((n) =>
    P(n, null, "iscii", { algo: "iscii" }),
  ),

  // Apple's tables list 0x20-0xFF; 0x00-0x1F and 0x7F are the standard controls (file notes).
  P(10000, null, "mac", um("VENDORS/APPLE/ROMAN.TXT"), { asciiControls: true }),
  P(10006, null, "mac", um("VENDORS/APPLE/GREEK.TXT"), { asciiControls: true }),
  P(10007, null, "mac", um("VENDORS/APPLE/CYRILLIC.TXT"), { asciiControls: true }),
  P(10029, null, "mac", um("VENDORS/APPLE/CENTEURO.TXT"), { asciiControls: true }),
  P(10079, null, "mac", um("VENDORS/APPLE/ICELAND.TXT"), { asciiControls: true }),
  P(10081, null, "mac", um("VENDORS/APPLE/TURKISH.TXT"), { asciiControls: true }),
  P(10082, null, "mac", um("VENDORS/APPLE/CROATIAN.TXT"), { asciiControls: true }),
  P(10010, null, "mac", um("VENDORS/APPLE/ROMANIAN.TXT"), { asciiControls: true }),
  // Apple's Arabic, Hebrew and Thai tables use compound (multi-code-point,
  // direction-tagged) mappings that Windows' code pages 10004/10005/10021 do
  // not; Mac Ukrainian has no separate Apple table. These use Windows' tables.
  ...[10004, 10005, 10017, 10021].map((n) => P(n, null, "mac", win(n))),
  P(10001, null, "cjk", win(10001), { base: 932 }),
  P(10002, null, "cjk", win(10002), { base: 950 }),
  P(10003, null, "cjk", win(10003), { base: 949 }),
  P(10008, null, "cjk", win(10008), { base: 936 }),

  // IBM CCSID 1133, Lao on an ISO 646 (ASCII) base; 1132 is IBM's EBCDIC
  // Lao. The table's one |3 entry (0xDF decodes to U+006B) is IBM's.
  P(1133, "IBM Lao (ASCII-based)", "misc", ucm("ibm-1133_P100-1997.ucm")),
  // IBM CPGID/CCSID 895: Japanese 7-bit Latin, the JIS X 0201 Roman set
  // (ISO 646-JP, ISO-IR 14), as registered by IBM. DOS software also used
  // "code page 895" for the Czech/Slovak Kamenicky set, a number no
  // registry gives it and for which no authoritative table exists; that set
  // is not provided.
  P(895, "IBM Japanese 7-bit Latin (JIS X 0201 Roman)", "misc", ucm("ibm-895_P100-1995.ucm")),
  P(20866, "KOI8-R Russian Cyrillic", "misc", um("VENDORS/MISC/KOI8-R.TXT")),
  P(21866, "KOI8-U Ukrainian Cyrillic", "misc", um("VENDORS/MISC/KOI8-U.TXT")),
  P(47451, "Atari ST/TT", "misc", um("VENDORS/MISC/ATARIST.TXT")),
  P(708, "Arabic (ASMO 708)", "misc", win(708)),
  ...[20105, 20106, 20107, 20108, 20261, 20269, 21027].map((n) => P(n, null, "misc", win(n))),
];

// Display names (Microsoft's code page descriptions).
const NAMES = {
  37: "IBM EBCDIC US-Canada",
  437: "OEM United States",
  500: "IBM EBCDIC International",
  708: "Arabic (ASMO 708)",
  720: "Arabic (Transparent ASMO); Arabic (DOS)",
  737: "OEM Greek (formerly 437G); Greek (DOS)",
  775: "OEM Baltic; Baltic (DOS)",
  808: "OEM Russian; Cyrillic + Euro symbol",
  850: "OEM Multilingual Latin 1; Western European (DOS)",
  852: "OEM Latin 2; Central European (DOS)",
  855: "OEM Cyrillic (primarily Russian)",
  857: "OEM Turkish; Turkish (DOS)",
  858: "OEM Multilingual Latin 1 + Euro symbol",
  860: "OEM Portuguese; Portuguese (DOS)",
  861: "OEM Icelandic; Icelandic (DOS)",
  862: "OEM Hebrew; Hebrew (DOS)",
  863: "OEM French Canadian; French Canadian (DOS)",
  864: "OEM Arabic; Arabic (864)",
  865: "OEM Nordic; Nordic (DOS)",
  866: "OEM Russian; Cyrillic (DOS)",
  869: "OEM Modern Greek; Greek, Modern (DOS)",
  870: "IBM EBCDIC Multilingual/ROECE (Latin 2)",
  872: "OEM Cyrillic (primarily Russian) + Euro Symbol",
  895: "IBM Japanese 7-bit Latin (JIS X 0201 Roman)",
  874: "Windows-874 Thai",
  875: "IBM EBCDIC Greek Modern",
  932: "Japanese Shift-JIS",
  936: "Simplified Chinese GBK",
  949: "Korean",
  950: "Traditional Chinese Big5",
  1010: "IBM EBCDIC French",
  1026: "IBM EBCDIC Turkish (Latin 5)",
  1047: "IBM EBCDIC Latin 1/Open System",
  1132: "IBM EBCDIC Lao",
  1133: "IBM Lao (ASCII-based)",
  1140: "IBM EBCDIC US-Canada (037 + Euro symbol)",
  1141: "IBM EBCDIC Germany (20273 + Euro symbol)",
  1142: "IBM EBCDIC Denmark-Norway (20277 + Euro symbol)",
  1143: "IBM EBCDIC Finland-Sweden (20278 + Euro symbol)",
  1144: "IBM EBCDIC Italy (20280 + Euro symbol)",
  1145: "IBM EBCDIC Latin America-Spain (20284 + Euro symbol)",
  1146: "IBM EBCDIC United Kingdom (20285 + Euro symbol)",
  1147: "IBM EBCDIC France (20297 + Euro symbol)",
  1148: "IBM EBCDIC International (500 + Euro symbol)",
  1149: "IBM EBCDIC Icelandic (20871 + Euro symbol)",
  1200: "UTF-16LE",
  1201: "UTF-16BE",
  1250: "Windows-1250 Central European",
  1251: "Windows-1251 Cyrillic",
  1252: "Windows-1252 Latin",
  1253: "Windows-1253 Greek",
  1254: "Windows-1254 Turkish",
  1255: "Windows-1255 Hebrew",
  1256: "Windows-1256 Arabic",
  1257: "Windows-1257 Baltic",
  1258: "Windows-1258 Vietnam",
  1361: "Korean (Johab)",
  10000: "MAC Roman",
  10001: "Japanese (Mac)",
  10002: "MAC Traditional Chinese (Big5)",
  10003: "Korean (Mac)",
  10004: "Arabic (Mac)",
  10005: "Hebrew (Mac)",
  10006: "Greek (Mac)",
  10007: "Cyrillic (Mac)",
  10008: "MAC Simplified Chinese (GB 2312)",
  10010: "Romanian (Mac)",
  10017: "Ukrainian (Mac)",
  10021: "Thai (Mac)",
  10029: "MAC Latin 2 (Central European)",
  10079: "Icelandic (Mac)",
  10081: "Turkish (Mac)",
  10082: "Croatian (Mac)",
  12000: "UTF-32LE",
  12001: "UTF-32BE",
  20000: "CNS Taiwan (Chinese Traditional)",
  20001: "TCA Taiwan",
  20002: "ETEN Taiwan (Chinese Traditional)",
  20003: "IBM5550 Taiwan",
  20004: "TeleText Taiwan",
  20005: "Wang Taiwan",
  20105: "Western European IA5 (IRV International Alphabet 5)",
  20106: "IA5 German (7-bit)",
  20107: "IA5 Swedish (7-bit)",
  20108: "IA5 Norwegian (7-bit)",
  20127: "US-ASCII (7-bit)",
  20261: "T.61",
  20269: "ISO 6937 Non-Spacing Accent",
  20273: "IBM EBCDIC Germany",
  20277: "IBM EBCDIC Denmark-Norway",
  20278: "IBM EBCDIC Finland-Sweden",
  20280: "IBM EBCDIC Italy",
  20284: "IBM EBCDIC Latin America-Spain",
  20285: "IBM EBCDIC United Kingdom",
  20290: "IBM EBCDIC Japanese Katakana Extended",
  20297: "IBM EBCDIC France",
  20420: "IBM EBCDIC Arabic",
  20423: "IBM EBCDIC Greek",
  20424: "IBM EBCDIC Hebrew",
  20833: "IBM EBCDIC Korean Extended",
  20838: "IBM EBCDIC Thai",
  20866: "KOI8-R Russian Cyrillic",
  20871: "IBM EBCDIC Icelandic",
  20880: "IBM EBCDIC Cyrillic Russian",
  20905: "IBM EBCDIC Turkish",
  20924: "IBM EBCDIC Latin 1/Open System (1047 + Euro symbol)",
  20932: "Japanese (JIS 0208-1990 and 0212-1990)",
  20936: "Simplified Chinese GB2312",
  20949: "Korean Wansung",
  21025: "IBM EBCDIC Cyrillic Serbian-Bulgarian",
  21027: "Extended/Ext Alpha Lowercase",
  21866: "KOI8-U Ukrainian Cyrillic",
  28591: "ISO-8859-1 Latin 1 Western European",
  28592: "ISO-8859-2 Latin 2 Central European",
  28593: "ISO-8859-3 Latin 3 South European",
  28594: "ISO-8859-4 Latin 4 North European",
  28595: "ISO-8859-5 Latin/Cyrillic",
  28596: "ISO-8859-6 Latin/Arabic",
  28597: "ISO-8859-7 Latin/Greek",
  28598: "ISO-8859-8 Latin/Hebrew",
  28599: "ISO-8859-9 Latin 5 Turkish",
  28600: "ISO-8859-10 Latin 6 Nordic",
  28601: "ISO-8859-11 Latin/Thai",
  28603: "ISO-8859-13 Latin 7 Baltic Rim",
  28604: "ISO-8859-14 Latin 8 Celtic",
  28605: "ISO-8859-15 Latin 9",
  28606: "ISO-8859-16 Latin 10",
  38598: "ISO 8859-8 Hebrew (ISO-Logical)",
  47451: "Atari ST/TT",
  50220: "ISO 2022 JIS Japanese with no halfwidth Katakana",
  50221: "ISO 2022 JIS Japanese with halfwidth Katakana",
  50222: "ISO 2022 Japanese JIS X 0201-1989 (1 byte Kana-SO/SI)",
  50225: "ISO 2022 Korean",
  50227: "ISO 2022 Simplified Chinese",
  51932: "EUC Japanese",
  51936: "EUC Simplified Chinese",
  51949: "EUC Korean",
  52936: "HZ-GB2312 Simplified Chinese",
  54936: "Simplified Chinese GB18030",
  57002: "ISCII Devanagari",
  57003: "ISCII Bengali",
  57004: "ISCII Tamil",
  57005: "ISCII Telugu",
  57006: "ISCII Assamese",
  57007: "ISCII Oriya",
  57008: "ISCII Kannada",
  57009: "ISCII Malayalam",
  57010: "ISCII Gujarati",
  57011: "ISCII Punjabi",
  65000: "UTF-7",
  65001: "UTF-8",
};
for (const p of PAGES) p.name ??= NAMES[p.cp];
if (PAGES.length !== Object.keys(NAMES).length || PAGES.some((p) => !p.name)) throw new Error("page list mismatch");

// Windows (.NET) names, from Microsoft's "Code Page Identifiers" table
// (https://learn.microsoft.com/windows/win32/intl/code-page-identifiers,
// ".NET Name" column). The table gives "EUC-JP" to both 20932 and 51932 and
// "iso-2022-jp" to both 50220 and 50222; the name goes to 51932 and 50220,
// the pages the IANA names EUC-JP and ISO-2022-JP denote.
export const WINDOWS_NAMES = {
  37: "IBM037", 437: "IBM437", 500: "IBM500", 708: "ASMO-708", 720: "DOS-720", 737: "ibm737", 775: "ibm775",
  850: "ibm850", 852: "ibm852", 855: "IBM855", 857: "ibm857", 858: "IBM00858", 860: "IBM860", 861: "ibm861",
  862: "DOS-862", 863: "IBM863", 864: "IBM864", 865: "IBM865", 866: "cp866", 869: "ibm869", 870: "IBM870",
  874: "windows-874", 875: "cp875", 932: "shift_jis", 936: "gb2312", 949: "ks_c_5601-1987", 950: "big5",
  1026: "IBM1026", 1047: "IBM01047", 1140: "IBM01140", 1141: "IBM01141", 1142: "IBM01142", 1143: "IBM01143",
  1144: "IBM01144", 1145: "IBM01145", 1146: "IBM01146", 1147: "IBM01147", 1148: "IBM01148", 1149: "IBM01149",
  1200: "utf-16", 1201: "unicodeFFFE", 1250: "windows-1250", 1251: "windows-1251", 1252: "windows-1252",
  1253: "windows-1253", 1254: "windows-1254", 1255: "windows-1255", 1256: "windows-1256", 1257: "windows-1257",
  1258: "windows-1258", 1361: "Johab", 10000: "macintosh", 10001: "x-mac-japanese", 10002: "x-mac-chinesetrad",
  10003: "x-mac-korean", 10004: "x-mac-arabic", 10005: "x-mac-hebrew", 10006: "x-mac-greek", 10007: "x-mac-cyrillic",
  10008: "x-mac-chinesesimp", 10010: "x-mac-romanian", 10017: "x-mac-ukrainian", 10021: "x-mac-thai",
  10029: "x-mac-ce", 10079: "x-mac-icelandic", 10081: "x-mac-turkish", 10082: "x-mac-croatian", 12000: "utf-32",
  12001: "utf-32BE", 20000: "x-Chinese_CNS", 20001: "x-cp20001", 20002: "x_Chinese-Eten", 20003: "x-cp20003",
  20004: "x-cp20004", 20005: "x-cp20005", 20105: "x-IA5", 20106: "x-IA5-German", 20107: "x-IA5-Swedish",
  20108: "x-IA5-Norwegian", 20127: "us-ascii", 20261: "x-cp20261", 20269: "x-cp20269", 20273: "IBM273",
  20277: "IBM277", 20278: "IBM278", 20280: "IBM280", 20284: "IBM284", 20285: "IBM285", 20290: "IBM290",
  20297: "IBM297", 20420: "IBM420", 20423: "IBM423", 20424: "IBM424", 20833: "x-EBCDIC-KoreanExtended",
  20838: "IBM-Thai", 20866: "koi8-r", 20871: "IBM871", 20880: "IBM880", 20905: "IBM905", 20924: "IBM00924",
  20936: "x-cp20936", 20949: "x-cp20949", 21025: "cp1025", 21866: "koi8-u", 28591: "iso-8859-1",
  28592: "iso-8859-2", 28593: "iso-8859-3", 28594: "iso-8859-4", 28595: "iso-8859-5", 28596: "iso-8859-6",
  28597: "iso-8859-7", 28598: "iso-8859-8", 28599: "iso-8859-9", 28603: "iso-8859-13", 28605: "iso-8859-15",
  38598: "iso-8859-8-i", 50220: "iso-2022-jp", 50221: "csISO2022JP", 50225: "iso-2022-kr", 50227: "x-cp50227",
  51932: "euc-jp", 51936: "EUC-CN", 51949: "euc-kr", 52936: "hz-gb-2312", 54936: "GB18030", 57002: "x-iscii-de",
  57003: "x-iscii-be", 57004: "x-iscii-ta", 57005: "x-iscii-te", 57006: "x-iscii-as", 57007: "x-iscii-or",
  57008: "x-iscii-ka", 57009: "x-iscii-ma", 57010: "x-iscii-gu", 57011: "x-iscii-pa", 65000: "utf-7", 65001: "utf-8",
};

// IANA Character Sets registry entries (by registry "Name") that denote a
// code page of this crate; all their names and aliases resolve to it. Where
// IANA registers a charset that Windows implements with a page (Shift_JIS,
// GB2312, KS_C_5601-1987, Big5, UTF-16, UTF-32), the page is the one Windows
// uses for that name. Windows names take precedence over IANA aliases
// (csISO2022JP is 50221's Windows name).
export const IANA = {
  "US-ASCII": 20127, "ISO_8859-1:1987": 28591, "ISO_8859-2:1987": 28592, "ISO_8859-3:1988": 28593,
  "ISO_8859-4:1988": 28594, "ISO_8859-5:1988": 28595, "ISO_8859-6:1987": 28596, "ISO_8859-7:1987": 28597,
  "ISO_8859-8:1988": 28598, "ISO_8859-9:1989": 28599, "ISO-8859-10": 28600, "TIS-620": 28601,
  "ISO-8859-13": 28603, "ISO-8859-14": 28604, "ISO-8859-15": 28605, "ISO-8859-16": 28606, "ISO_8859-8-I": 38598,
  Shift_JIS: 932, "Windows-31J": 932, Extended_UNIX_Code_Packed_Format_for_Japanese: 51932, CP51932: 51932,
  "KS_C_5601-1987": 949, "EUC-KR": 51949, "ISO-2022-KR": 50225, "ISO-2022-JP": 50220, CP50220: 50220,
  "ISO-2022-CN": 50227, GBK: 936, GB2312: 936, GB18030: 54936, "HZ-GB-2312": 52936, Big5: 950,
  "UTF-8": 65001, "UTF-7": 65000, "UTF-16LE": 1200, "UTF-16": 1200, "UTF-16BE": 1201, "UTF-32LE": 12000,
  "UTF-32": 12000, "UTF-32BE": 12001, macintosh: 10000, "KOI8-R": 20866, "KOI8-U": 21866, "T.61-8bit": 20261,
  IBM037: 37, IBM273: 20273, IBM277: 20277, IBM278: 20278, IBM280: 20280, IBM284: 20284, IBM285: 20285,
  IBM290: 20290, IBM297: 20297, IBM420: 20420, IBM423: 20423, IBM424: 20424, IBM437: 437, IBM500: 500,
  IBM775: 775, IBM850: 850, IBM852: 852, IBM855: 855, IBM857: 857, IBM860: 860, IBM861: 861, IBM862: 862,
  IBM863: 863, IBM864: 864, IBM865: 865, IBM866: 866, IBM869: 869, IBM870: 870, IBM871: 20871, IBM880: 20880,
  IBM905: 20905, IBM1026: 1026, IBM1047: 1047, IBM00858: 858, IBM00924: 20924, IBM01140: 1140, IBM01141: 1141,
  IBM01142: 1142, IBM01143: 1143, IBM01144: 1144, IBM01145: 1145, IBM01146: 1146, IBM01147: 1147,
  IBM01148: 1148, IBM01149: 1149, "windows-874": 874, "windows-1250": 1250, "windows-1251": 1251,
  "windows-1252": 1252, "windows-1253": 1253, "windows-1254": 1254, "windows-1255": 1255, "windows-1256": 1256,
  "windows-1257": 1257, "windows-1258": 1258,
  // ISO 646-JP (ISO-IR 14), the JIS X 0201 Roman set: IBM's CPGID 895.
  "JIS_C6220-1969-ro": 895,
};
