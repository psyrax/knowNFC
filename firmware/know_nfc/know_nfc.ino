#include "reader.h"
#include <stdio.h>
#include <string.h>


static void hexBytes(char *out, const uint8_t *bytes, size_t size) {
  const char digits[] = "0123456789ABCDEF";
  for (size_t i = 0; i < size; ++i) {
    *out++ = digits[bytes[i] >> 4];
    *out++ = digits[bytes[i] & 15];
  }
  *out = 0;
}

static const char *reasonName(Result reason) {
  switch (reason) {
    case Result::NoTag: return "NO_TAG";
    case Result::MultipleTags: return "MULTIPLE_TAGS";
    case Result::Removed: return "REMOVED";
    case Result::Denied: return "DENIED";
    case Result::Unsupported: return "UNSUPPORTED";
    case Result::Timeout: return "TIMEOUT";
    case Result::Limit: return "LIMIT";
    default: return "INTERNAL";
  }
}

void Capture::issue(Result reason, const char *kind) {
  if (reason == Result::Ok) return;
  partial = true;
  char line[72];
  snprintf(line, sizeof(line), "ERROR %lu %s %s\n", (unsigned long)id, reasonName(reason), kind);
  Serial.print(line);
}

Result Capture::data(const char *kind, uint32_t offset, const uint8_t *bytes, size_t size) {
  if (!size || size > 128) return Result::Internal;
  if (total + size > 16384) return Result::Limit;
  char line[310];
  int n = snprintf(line, sizeof(line), "DATA %lu %s %lu ", (unsigned long)id, kind, (unsigned long)offset);
  hexBytes(line + n, bytes, size);
  line[n + 2 * size] = '\n';
  Serial.write((const uint8_t *)line, n + 2 * size + 1);
  total += size;
  return Result::Ok;
}

static void meta(uint32_t id, const char *key, const char *value) {
  char line[110];
  snprintf(line, sizeof(line), "META %lu %s %s\n", (unsigned long)id, key, value);
  Serial.print(line);
}

static void metaBytes(uint32_t id, const char *key, const uint8_t *value, size_t size) {
  char hex[65];
  if (size && size <= 32) {
    hexBytes(hex, value, size);
    meta(id, key, hex);
  }
}

void Capture::ndefFailure(const char *stage, uint16_t statusWord) {
  meta(id, "ndef_stage", stage);
  if (statusWord) {
    uint8_t bytes[] = {uint8_t(statusWord >> 8), uint8_t(statusWord)};
    metaBytes(id, "ndef_sw", bytes, sizeof(bytes));
  }
}

void Capture::mobilityApplication(uint16_t statusWord, const uint8_t *aid, size_t size) {
  uint8_t bytes[] = {uint8_t(statusWord >> 8), uint8_t(statusWord)};
  if (!statusWord) return;
  metaBytes(id, "cdmx_mi_sw", bytes, sizeof(bytes));
  if (statusWord == 0x9000) metaBytes(id, "cdmx_mi_aid", aid, size);
}

void Capture::paymentStatus(uint16_t statusWord) {
  uint8_t bytes[] = {uint8_t(statusWord >> 8), uint8_t(statusWord)};
  if (statusWord && statusWord != 0x6a82) metaBytes(id, "emv_sw", bytes, sizeof(bytes));
}

void Capture::paymentApplication(const uint8_t *aid, size_t size) {
  metaBytes(id, "emv_aid", aid, size);
}

void Capture::identity(const Tag &tag) {
  const char *technologies[] = {"NFC_A", "NFC_B", "NFC_F", "ACTIVE_A", "UNKNOWN", "ACTIVE_F", "NFC_V"};
  const char *protocols[] = {"UNKNOWN", "T1T", "T2T", "T3T", "ISO_DEP", "NFC_DEP", "ISO15693"};
  meta(id, "technology", tag.technology < 7 ? technologies[tag.technology] : "UNKNOWN");
  meta(id, "protocol", tag.protocol < 7 ? protocols[tag.protocol] : tag.protocol == 0x80 ? "MIFARE" : "UNKNOWN");
  metaBytes(id, "uid", tag.uid, tag.uidSize);
  if (tag.hasAtqa) metaBytes(id, "atqa", tag.atqa, 2);
  if (tag.hasSak) metaBytes(id, "sak", &tag.sak, 1);
  metaBytes(id, "ats", tag.ats, tag.atsSize);
  metaBytes(id, "sensb", tag.sensb, tag.sensbSize);
  metaBytes(id, "attrib", tag.attrib, tag.attribSize);
}

static void readCard(uint32_t id, bool trace) {
  Capture capture{id, uint32_t(millis()), 0, false, trace};
  char line[64];
  snprintf(line, sizeof(line), "BEGIN %lu 1\n", (unsigned long)id);
  Serial.print(line);
  Tag tag{};
  bool ready = prepareRadio();
  if (trace && !ready) meta(id, "fault", "RADIO_SETUP");
  Result result = ready ? detectTag(capture, tag) : Result::Internal;
  if (result == Result::Ok) {
    capture.identity(tag);
    readPublicData(capture, tag);
  } else {
    capture.issue(result, "NDEF");
  }
  powerDownRadio();
  snprintf(line, sizeof(line), "END %lu %s %lu\n", (unsigned long)id,
           capture.partial ? "partial" : "complete", (unsigned long)capture.total);
  Serial.print(line);
}

static void dispatch(char *line) {
  bool ping = strncmp(line, "PING ", 5) == 0;
  bool trace = strncmp(line, "TRACE ", 6) == 0;
  if (!ping && !trace && strncmp(line, "READ ", 5) != 0) return;
  const char *digits = line + (trace ? 6 : 5);
  if (!*digits) return;
  uint32_t id = 0;
  while (*digits) {
    char c = *digits++;
    if (c < '0' || c > '9' || id > (UINT32_MAX - (c - '0')) / 10) return;
    id = id * 10 + c - '0';
  }
  if (ping) {
    char reply[40];
    snprintf(reply, sizeof(reply), "PONG %lu 1 1.3\n", (unsigned long)id);
    Serial.print(reply);
  } else {
    readCard(id, trace);
  }
}

void setup() {
  Serial.begin(115200);
}

void loop() {
  static char command[512]; // 511 payload bytes plus NUL. LF is the final wire byte.
  static size_t used;
  static bool discard;
  while (Serial.available()) {
    int ch = Serial.read();
    if (ch == '\n') {
      if (!discard) {
        if (used && command[used - 1] == '\r') --used;
        command[used] = 0;
        dispatch(command);
      }
      used = 0;
      discard = false;
    } else if (used == sizeof(command) - 1 || ch <= 0 || ch > 127) {
      discard = true;
    } else if (!discard) {
      command[used++] = char(ch);
    }
  }
}
