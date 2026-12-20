#include "reader.h"
#include <Electroniccats_PN7150.h>
#include <stdio.h>
#include <string.h>

namespace {
constexpr uint8_t ven = 13;
Electroniccats_PN7150 nfc(11, ven, 0x28, PN7150);
uint8_t packet[MAX_NCI_FRAME_SIZE];
uint8_t credits, maxPayload;

// One line per NCI packet: "NCI <id> RX|TX <hex>". Only TRACE requests print them.
void tracePacket(const Capture &capture, const char *direction, const uint8_t *bytes, size_t length) {
  if (!capture.trace) return;
  char text[24];
  snprintf(text, sizeof(text), "NCI %lu %s ", (unsigned long)capture.id, direction);
  Serial.print(text);
  for (size_t i = 0; i < length; ++i) {
    snprintf(text, sizeof(text), "%02X", bytes[i]);
    Serial.print(text);
  }
  Serial.print("\n");
}

Result receive(const Capture &capture, uint32_t since, uint32_t interval) {
  while (!capture.expired() && uint32_t(millis() - since) < interval) {
    size_t length = nfc.readData(packet);
    if (length) {
      tracePacket(capture, "RX", packet, length);
      if (length < 3 || length != size_t(packet[2]) + 3) return Result::Internal;
      if (packet[0] == 0x61 && packet[1] == 6) {
        return packet[2] == 2 && packet[4] == 2 ? Result::Removed : Result::Internal;
      }
      if (packet[0] == 0x60 && (packet[1] == 7 || packet[1] == 8)) {
        return packet[2] && packet[3] == 0xB2 ? Result::Timeout : Result::Internal;
      }
      return Result::Ok;
    }
    delay(1);
  }
  return Result::Timeout;
}

bool grantCredits() {
  if (packet[0] != 0x60 || packet[1] != 6 || !packet[2] ||
      packet[2] != 1 + 2 * packet[3]) return false;
  for (size_t i = 4; i < 3u + packet[2]; i += 2) {
    if (packet[i] == 0 && credits != 255) {
      unsigned count = credits + packet[i + 1];
      credits = count < 255 ? count : 254;
    }
  }
  return true;
}

Result activation(Tag &tag) {
  // NCI 1.0 RF_INTF_ACTIVATED_NTF, variable technology and activation fields.
  if (packet[2] < 11) return Result::Internal;
  const uint8_t *p = packet + 10;
  size_t n = packet[9];
  if (n + 11 > packet[2] || n + 11 + p[n + 3] != packet[2]) return Result::Internal;
  const uint8_t *act = p + n + 4;
  size_t actSize = p[n + 3];
  tag.interfaceId = packet[4];
  tag.protocol = packet[5];
  tag.technology = packet[6];
  maxPayload = packet[7];
  credits = packet[8];
  switch (tag.technology) {
    case 0: {
      if (n < 4 || p[2] > sizeof(tag.uid) || size_t(4 + p[2]) > n) return Result::Internal;
      memcpy(tag.atqa, p, 2);
      tag.hasAtqa = true;
      tag.uidSize = p[2];
      memcpy(tag.uid, p + 3, tag.uidSize);
      size_t sak = 3 + tag.uidSize;
      if (p[sak] > 1 || sak + 1 + p[sak] != n) return Result::Internal;
      if (p[sak]) { tag.hasSak = true; tag.sak = p[sak + 1]; }
      if (tag.interfaceId == 2 && actSize) {
        if (act[0] + 1u != actSize || actSize > sizeof(tag.ats)) return Result::Internal;
        // NCI omits the ATS length byte on RF. Restore it from the checked length.
        tag.atsSize = actSize;
        tag.ats[0] = actSize;
        memcpy(tag.ats + 1, act + 1, act[0]);
      }
      break;
    }
    case 1: // SENSB_RES starts with the four-byte PUPI.
      if (n < 5 || p[0] + 1u != n) return Result::Internal;
      tag.uidSize = 4;
      memcpy(tag.uid, p + 1, 4);
      if (p[0] <= sizeof(tag.sensb)) {
        tag.sensbSize = p[0];
        memcpy(tag.sensb, p + 1, tag.sensbSize);
      }
      if (tag.interfaceId == 2 && actSize && act[0] + 1u == actSize &&
          act[0] <= sizeof(tag.attrib)) {
        tag.attribSize = act[0];
        memcpy(tag.attrib, act + 1, tag.attribSize);
      }
      break;
    case 2: // SENSF_RES starts with the eight-byte NFCID2.
      if (n < 10 || p[1] + 2u != n) return Result::Internal;
      tag.uidSize = 8;
      memcpy(tag.uid, p + 2, 8);
      break;
    case 6:
      if (n != 10) return Result::Internal;
      tag.uidSize = 8;
      for (size_t i = 0; i < 8; ++i) tag.uid[i] = p[9 - i];
      break;
  }
  return Result::Ok;
}

uint8_t interfaceFor(uint8_t protocol) {
  if (protocol == 4) return 2;
  if (protocol == 5) return 3;
  if (protocol == 0x80) return 0x80;
  return 1;
}
} // namespace

bool prepareRadio() {
  // The library defaults to reader/writer (passive polling) mode.
  return !nfc.connectNCI() && !nfc.configureSettings() && !nfc.configMode();
}

void powerDownRadio() {
  digitalWrite(ven, LOW); // End the RF session and discard pending notifications.
  memset(packet, 0, sizeof(packet));
}

Result detectTag(const Capture &capture, Tag &tag) {
  if (nfc.startDiscovery()) return Result::Internal;
  uint32_t since = millis();
  uint8_t selectedId = 0, protocol = 0;
  for (;;) {
    Result r = receive(capture, since, 5000);
    if (r == Result::Timeout && !selectedId && !capture.expired()) return Result::NoTag;
    if (r != Result::Ok) return r;
    if (packet[0] == 0x61 && packet[1] == 5) {
      if (selectedId && (packet[2] < 3 || packet[3] != selectedId || packet[5] != protocol))
        return Result::Internal;
      return activation(tag);
    }
    if (packet[0] == 0x61 && packet[1] == 3) {
      if (packet[2] < 5 || packet[2] != 5 + packet[6] || !packet[3]) return Result::Internal;
      if (selectedId && selectedId != packet[3]) return Result::MultipleTags;
      // A single endpoint can advertise multiple protocols under the same ID.
      if (!selectedId || packet[4] == 4) protocol = packet[4];
      selectedId = packet[3];
      switch (packet[2 + packet[2]]) {
        case 2: continue;
        case 1: return Result::Limit; // Incomplete collision resolution.
        case 0: break;
        default: return Result::Internal;
      }
      uint8_t select[] = {0x21, 4, 3, selectedId, protocol, interfaceFor(protocol)};
      tracePacket(capture, "TX", select, sizeof(select));
      if (nfc.writeData(select, sizeof(select))) return Result::Internal;
    } else if (packet[0] == 0x41 && packet[1] == 4 && (packet[2] != 1 || packet[3])) {
      return Result::Internal;
    }
  }
}

Result exchange(const Capture &capture, const uint8_t *command, size_t length, Reply &reply) {
  reply.size = 0;
  if (capture.expired()) return Result::Timeout;
  if (length > maxPayload || length > 32) return Result::Limit;
  uint32_t since = millis();
  while (!credits) {
    Result r = receive(capture, since, 1000);
    if (r != Result::Ok) return r;
    if (!grantCredits()) return Result::Internal;
  }
  uint8_t request[35] = {0, 0, uint8_t(length)};
  memcpy(request + 3, command, length);
  tracePacket(capture, "TX", request, length + 3);
  if (nfc.writeData(request, length + 3)) return Result::Internal;
  if (credits != 255) --credits;
  for (;;) {
    Result r = receive(capture, since, 1000);
    if (r != Result::Ok) return r;
    if (grantCredits()) continue;
    // Ignore informational controller notifications (e.g. ISO-DEP WTX).
    if ((packet[0] & 0xE0) == 0x60) continue;
    if ((packet[0] != 0 && packet[0] != 0x10) || packet[1] != 0) return Result::Internal;
    if (reply.size + packet[2] > sizeof(reply.bytes)) return Result::Limit;
    memcpy(reply.bytes + reply.size, packet + 3, packet[2]);
    reply.size += packet[2];
    if (packet[0] == 0) return Result::Ok;
  }
}
