#include "reader.h"
#include <algorithm>
#include <string.h>
#include <stdio.h>

namespace {
using R = Result;
constexpr size_t maxMemory = 8192;
uint8_t memory[maxMemory]; // Volatile workspace, cleared after each request.

unsigned be16(const uint8_t *p) { return (unsigned(p[0]) << 8) | p[1]; }

// Frame RF carries one trailing status byte. ISO-DEP instead returns ISO 7816 SW1/SW2.
R frame(const Capture &capture, const uint8_t *cmd, size_t len, Reply &reply) {
  R r = exchange(capture, cmd, len, reply);
  if (r != R::Ok) return r;
  if (!reply.size) return R::Internal;
  uint8_t status = reply.bytes[--reply.size];
  if (status == 0xB2) return R::Timeout;
  return status ? R::Internal : R::Ok;
}

// Decode physical memory into a logical TLV stream. Keep lock bytes and reserved
// memory in the raw capture while excluding them from the reconstructed NDEF.
R readTlv(Capture &capture, size_t pos, size_t end, bool type1, bool controls, R missing) {
  uint8_t skip[maxMemory / 8]{};
  if (type1) memset(skip + 104 / 8, 0xff, 3); // Static lock/reserved, bytes 104..127.
  auto next = [&](uint8_t &b) -> bool {
    while (pos < end && (skip[pos / 8] & (1u << (pos % 8)))) ++pos;
    if (pos == end) return false;
    b = memory[pos++];
    return true;
  };
  uint8_t type;
  while (next(type)) {
    if (type == 0) continue;
    if (type == 0xfe) return R::Unsupported; // No NDEF TLV.
    uint8_t first;
    if (!next(first)) return missing;
    size_t length = first;
    if (first == 255) {
      uint8_t hi, lo;
      if (!next(hi) || !next(lo)) return missing;
      length = (size_t(hi) << 8) | lo;
    }
    if (controls && (type == 1 || type == 2)) {
      uint8_t addr, count, units;
      if (length != 3) return R::Unsupported;
      if (!next(addr) || !next(count) || !next(units)) return missing;
      size_t start = ((size_t(addr) >> 4) << (units & 15)) + (addr & 15);
      size_t size = count ? count : 256;
      if (type == 1) size = (size + 7) / 8;
      if (start < pos) return R::Unsupported;
      for (size_t i = start; i < std::min(end, start + size); ++i) skip[i / 8] |= 1u << (i % 8);
    } else if (type == 3) {
      uint8_t chunk[128];
      for (size_t offset = 0; offset < length;) {
        size_t used = 0;
        while (used < sizeof(chunk) && used < length - offset && next(chunk[used])) ++used;
        if (!used) return missing;
        R r = capture.data("NDEF", offset, chunk, used);
        if (r != R::Ok) return r;
        offset += used;
      }
      return R::Ok;
    } else {
      uint8_t byte;
      for (size_t i = 0; i < length; ++i) if (!next(byte)) return missing;
    }
  }
  return missing;
}

R pages(Capture &capture, size_t &used) {
  size_t pages = 4;
  for (size_t page = 0; page < pages;) {
    if (page >= 256) return R::Limit; // Single-sector READ, eight-bit address.
    size_t start = std::min(page, pages - 4);
    uint8_t cmd[] = {0x30, uint8_t(start)};
    Reply reply;
    R r = frame(capture, cmd, sizeof(cmd), reply);
    if (r != R::Ok) return r;
    if (reply.size == 1) return R::Unsupported; // NAK does not prove authentication is required.
    if (reply.size != 16) return R::Internal;
    for (size_t i = page - start; i < 4; ++i) {
      const uint8_t *data = reply.bytes + 4 * i;
      r = capture.data("T2_PAGE", page, data, 4);
      if (r != R::Ok) return r;
      memcpy(memory + used, data, 4);
      used += 4;
      ++page;
    }
    if (start == 0) {
      if (memory[12] != 0xE1 || memory[13] >> 4 != 1 || !memory[14]) return R::Unsupported;
      if (memory[15] & 0xf0) return R::Denied;
      pages = 4 + 2 * size_t(memory[14]);
    }
  }
  return R::Ok;
}

R blocks(Capture &capture, const Tag &tag, size_t &used) {
  if (tag.uidSize != 8) return R::Internal;
  size_t blockSize = 0;
  for (unsigned index = 0; used < maxMemory; ++index) {
    // Address the activated UID. ISO15693 transmits the ID least significant byte first.
    bool extended = index > 255;
    uint8_t cmd[] = {0x22, uint8_t(extended ? 0x30 : 0x20), 0,0,0,0,0,0,0,0,
                     uint8_t(index), uint8_t(index >> 8)};
    for (size_t i = 0; i < 8; ++i) cmd[2 + i] = tag.uid[7 - i];
    Reply reply;
    R r = frame(capture, cmd, extended ? 12 : 11, reply);
    if (r != R::Ok) return r;
    if (reply.size < 2) return R::Internal;
    if (reply.bytes[0] & 1) {
      uint8_t error = reply.bytes[1];
      if (error == 0x10 && index) return R::Ok; // Specified block does not exist.
      if (error == 0x15) return R::Denied; // Specified block is protected.
      if (extended && error == 1) return R::Limit;
      return R::Unsupported;
    }
    size_t n = reply.size - 1;
    if (n > 32 || (index && n != blockSize)) return R::Internal;
    blockSize = n;
    if (used + n > maxMemory) return R::Limit;
    r = capture.data("T5_BLOCK", index, reply.bytes + 1, n);
    if (r != R::Ok) return r;
    memcpy(memory + used, reply.bytes + 1, n);
    used += n;
    if (used >= 4 && (memory[0] == 0xE1 || memory[0] == 0xE2) && (memory[1] & 12))
      return R::Denied;
  }
  return R::Limit;
}

R type5Ndef(Capture &capture, size_t used, R raw) {
  if (used < 4) return raw == R::Ok ? R::Internal : raw;
  if ((memory[0] != 0xE1 && memory[0] != 0xE2) || memory[1] >> 6 != 1) return R::Unsupported;
  if (memory[1] & 12) return R::Denied;
  size_t start = memory[2] ? 4 : 8;
  if (used < start) return raw == R::Ok ? R::Internal : raw;
  size_t size = 8u * (memory[2] ? memory[2] : be16(memory + 6));
  if (!size) return R::Unsupported;
  return readTlv(capture, start, std::min(used, start + size), false, false,
                 raw == R::Ok ? R::Unsupported : raw);
}

R type1(Capture &capture) {
  uint8_t rid[7] = {0x78};
  Reply reply;
  R r = frame(capture, rid, sizeof(rid), reply);
  if (r != R::Ok) return r;
  if (reply.size != 6) return R::Internal;
  uint8_t readAll[7]{};
  memcpy(readAll + 3, reply.bytes + 2, 4);
  r = frame(capture, readAll, sizeof(readAll), reply);
  if (r != R::Ok) return r;
  if (reply.size != 122) return R::Internal;
  memcpy(memory, reply.bytes + 2, 120);
  if (memory[8] != 0xE1 || memory[9] >> 4 != 1) return R::Unsupported;
  if (memory[11] & 0xf0) return R::Denied;
  size_t end = 8 * (size_t(memory[10]) + 1);
  if (end < 12) return R::Unsupported;
  size_t used = std::min<size_t>(end, 128);
  // Addresses 104..127 are excluded by readTlv. RALL only returns bytes 0..119.
  while (used < end) {
    uint8_t cmd[14] = {2, uint8_t(used / 8)};
    memcpy(cmd + 10, readAll + 3, 4);
    r = frame(capture, cmd, sizeof(cmd), reply);
    if (r != R::Ok) break;
    if (reply.size != 9 || reply.bytes[0] != cmd[1]) { r = R::Internal; break; }
    memcpy(memory + used, reply.bytes + 1, 8);
    used += 8;
  }
  R ndef = readTlv(capture, 12, used, true, true, r == R::Ok ? R::Unsupported : r);
  return ndef == R::Ok ? r : ndef;
}

R type3(Capture &capture, const Tag &tag) {
  if (tag.uidSize != 8) return R::Internal;
  // FeliCa CHECK, public NFC Forum NDEF read-only service 000Bh, one block per exchange.
  uint8_t cmd[] = {16, 6, 0,0,0,0,0,0,0,0, 1,0x0b,0,1,0x80,0,0};
  memcpy(cmd + 2, tag.uid, 8);
  size_t length = 0, offset = 0;
  for (unsigned block = 0;; ++block) {
    cmd[0] = block <= 255 ? 16 : 17;
    cmd[14] = block <= 255 ? 0x80 : 0;
    cmd[15] = uint8_t(block);
    cmd[16] = uint8_t(block >> 8);
    Reply reply;
    R r = frame(capture, cmd, cmd[0], reply);
    if (r != R::Ok) return r;
    if (reply.size < 12 || reply.bytes[0] != reply.size || reply.bytes[1] != 7 ||
        memcmp(reply.bytes + 2, tag.uid, 8)) return R::Internal;
    if (reply.bytes[10] || reply.bytes[11]) return R::Unsupported;
    if (reply.size != 29 || reply.bytes[12] != 1) return R::Internal;
    const uint8_t *b = reply.bytes + 13;
    if (!block) {
      unsigned sum = 0;
      for (int i = 0; i < 14; ++i) sum += b[i];
      if ((b[0] >> 4) != 1 || sum != be16(b + 14) || b[9]) return R::Unsupported;
      length = (uint32_t(b[11]) << 16) | be16(b + 12);
      if (length > 16u * be16(b + 3)) return R::Internal;
    } else {
      size_t n = std::min<size_t>(16, length - offset);
      r = capture.data("NDEF", offset, b, n);
      if (r != R::Ok) return r;
      offset += n;
    }
    if (offset == length) return R::Ok;
  }
}

R apdu(const Capture &capture, const uint8_t *cmd, size_t len, Reply &reply) {
  reply.statusWord = 0;
  R r = exchange(capture, cmd, len, reply);
  if (r != R::Ok) return r;
  if (reply.size < 2) return R::Internal;
  reply.size -= 2;
  unsigned sw = be16(reply.bytes + reply.size);
  reply.statusWord = sw;
  if (sw == 0x9000) return R::Ok;
  if ((sw & 0xff00) == 0x6900 || sw == 0x6982 || sw == 0x6300) return R::Denied;
  return R::Unsupported;
}

R readBinary(const Capture &capture, unsigned offset, uint8_t n, Reply &reply) {
  uint8_t cmd[] = {0, 0xb0, uint8_t(offset >> 8), uint8_t(offset), n};
  R r = apdu(capture, cmd, sizeof(cmd), reply);
  if (r == R::Ok && reply.size != n) return R::Internal;
  return r;
}

R type4(Capture &capture, bool &absent) {
  uint8_t app[] = {0,0xa4,4,0,7,0xd2,0x76,0,0,0x85,1,1,0};
  Reply reply;
  R r = apdu(capture, app, sizeof(app), reply);
  uint8_t select[] = {0,0xa4,0,0x0c,2,0xe1,3};
  if (r == R::Unsupported) {
    app[11] = 0;
    select[3] = 0;
    r = apdu(capture, app, sizeof(app) - 1, reply);
  }
  if (r != R::Ok) {
    // Cards answer an unknown application in several ways: 6A82, 6700, 6D00...
    absent = r == R::Unsupported;
    capture.ndefFailure("SELECT_NDEF", reply.statusWord);
    return r;
  }
  r = apdu(capture, select, sizeof(select), reply);
  if (r != R::Ok) { capture.ndefFailure("SELECT_CC", reply.statusWord); return r; }
  r = readBinary(capture, 0, 15, reply);
  if (r != R::Ok) { capture.ndefFailure("READ_CC", reply.statusWord); return r; }
  const uint8_t *cc = reply.bytes;
  unsigned mle = be16(cc + 3);
  if (be16(cc) < 15 || (cc[2] >> 4) < 1 || (cc[2] >> 4) > 3 || mle < 15 ||
      cc[7] != 4 || cc[8] != 6) return R::Unsupported;
  if (cc[13] != 0) return R::Denied;
  unsigned capacity = be16(cc + 11);
  select[5] = cc[9];
  select[6] = cc[10];
  r = apdu(capture, select, sizeof(select), reply);
  if (r != R::Ok) return r;
  r = readBinary(capture, 0, 2, reply);
  if (r != R::Ok) return r;
  unsigned length = be16(reply.bytes);
  r = capture.data("T4_FILE", 0, reply.bytes, 2);
  if (r != R::Ok) return r;
  if (length + 2u > capacity) return R::Internal;
  for (unsigned pos = 0; pos < length;) {
    unsigned n = std::min<unsigned>(128, std::min(mle, length - pos));
    r = readBinary(capture, pos + 2, n, reply);
    if (r != R::Ok) return r;
    r = capture.data("T4_FILE", pos + 2, reply.bytes, n);
    if (r != R::Ok) return r;
    r = capture.data("NDEF", pos, reply.bytes, n);
    if (r != R::Ok) return r;
    pos += n;
  }
  return R::Ok;
}
// These Calypso files are candidates for public reading. Their contents and
// access conditions depend on the operator's personalization of the card.
R saveReply(Capture &capture, const char *kind, const Reply &reply) {
  for (size_t offset = 0; offset < reply.size; offset += 128) {
    size_t n = std::min<size_t>(128, reply.size - offset);
    R r = capture.data(kind, offset, reply.bytes + offset, n);
    if (r != R::Ok) return r;
  }
  return R::Ok;
}

void mobilityRecords(Capture &capture) {
  const uint8_t directory[] = {0, 0xca, 0, 0xc0, 0};
  Reply list{};
  R r = apdu(capture, directory, sizeof(directory), list);
  if (r == R::Ok) r = saveReply(capture, "CDMX_MI_DIR", list);
  if (r != R::Ok) { capture.issue(r, "CDMX_MI_DIR"); return; }

  // Calypso EF List: C0 containing C1 06 [LID, SFI, type, size, count].
  size_t header = list.size > 2 && list.bytes[1] == 0x81 ? 3 : 2;
  if (list.size < header || list.bytes[0] != 0xc0 ||
      list.bytes[header-1] != list.size-header || (list.size-header) % 8) {
    capture.issue(R::Unsupported, "CDMX_MI_DIR");
    return;
  }
  uint32_t files = 0;
  for (size_t pos = header; pos < list.size; pos += 8) {
    const uint8_t *entry = list.bytes + pos;
    const uint8_t file = entry[4], type = entry[5], length = entry[6], count = entry[7];
    if (entry[0] != 0xc1 || entry[1] != 6 || !file || file > 30 ||
        (files & (1ul << file))) {
      capture.issue(R::Unsupported, "CDMX_MI_DIR");
      return;
    }
    files |= 1ul << file;
    char kind[32];
    snprintf(kind, sizeof(kind), "CDMX_MI_SFI_%02X", file);
    if (type != 2 && type != 4) { // Linear and cyclic record files.
      capture.issue(R::Unsupported, kind);
      continue;
    }
    if (!length || !count || length > sizeof(Reply::bytes)-2) {
      capture.issue(R::Limit, kind);
      continue;
    }
    for (unsigned rec = 1; rec <= count; ++rec) {
      uint8_t cmd[] = {0, 0xb2, uint8_t(rec), uint8_t((file << 3) | 4), length};
      Reply reply{};
      r = apdu(capture, cmd, sizeof(cmd), reply);
      snprintf(kind, sizeof(kind), "CDMX_MI_SFI_%02X_R_%u", file, rec);
      if (r == R::Ok)
        r = reply.size == length ? saveReply(capture, kind, reply) : R::Internal;
      if (r == R::Ok) continue;
      capture.issue(r, kind);
      if (r == R::Denied || r == R::Unsupported) break; // Respect per-file access conditions.
      return;
    }
  }
}

bool mobility(Capture &capture) {
  static const uint8_t aids[][14] = {
    {'0','E','T','P','.','I','C','A',0xd4,0x84,1,1,0x92,1},
    {'1','T','I','C','.','I','C','A',0xd4,0x84,1,1,0x93,1},
    {'3','M','T','R','.','I','C','A',0xd4,0x84,1,1,0x90,1},
    {'1','T','I','C','.','I','C','A',0xd4,0x84,1,1,0x91,1} // Also used outside Mexico.
  };
  uint8_t cmd[20] = {0, 0xa4, 4, 0, 14};
  Reply reply{};
  for (const auto &aid : aids) {
    memcpy(cmd + 5, aid, sizeof(aid));
    R r = apdu(capture, cmd, sizeof(cmd), reply);
    if (reply.statusWord == 0x6a82) continue;
    capture.mobilityApplication(reply.statusWord, aid, sizeof(aid));
    if (r != R::Ok) {
      capture.issue(r, "CDMX_MI_SELECT");
      return false;
    }
    r = saveReply(capture, "CDMX_MI_FCI", reply);
    capture.issue(r, "CDMX_MI_FCI");
    if (r == R::Ok) mobilityRecords(capture);
    return true;
  }
  capture.mobilityApplication(reply.statusWord, nullptr, 0);
  return false;
}
// Walk BER-TLV data, descending into constructed objects, and return the value
// of the first object with this tag.
const uint8_t *findTag(const uint8_t *bytes, size_t size, unsigned wanted, size_t &length) {
  for (size_t pos = 0; pos < size;) {
    if (bytes[pos] == 0 || bytes[pos] == 0xff) { ++pos; continue; } // Padding.
    bool constructed = bytes[pos] & 0x20;
    unsigned tag = bytes[pos++];
    if ((tag & 0x1f) == 0x1f) {
      do {
        if (pos == size || tag > 0xffff) return nullptr;
        tag = (tag << 8) | bytes[pos];
      } while (bytes[pos++] & 0x80);
    }
    if (pos == size) return nullptr;
    size_t n = bytes[pos++];
    if (n == 0x81 || n == 0x82) {
      size_t count = n & 3;
      if (size - pos < count) return nullptr;
      for (n = 0; count; --count) n = (n << 8) | bytes[pos++];
    } else if (n > 0x82) {
      return nullptr;
    }
    if (n > size - pos) return nullptr;
    if (tag == wanted) { length = n; return bytes + pos; }
    if (constructed) {
      const uint8_t *found = findTag(bytes + pos, n, wanted, length);
      if (found) return found;
    }
    pos += n;
  }
  return nullptr;
}

// A contactless payment card lists its applications in the PPSE directory.
// Everything read here is what the card hands to any terminal before a payment
// starts: no GET PROCESSING OPTIONS, so no transaction is opened and the card's
// transaction counter stays put.
bool payment(Capture &capture) {
  static const uint8_t directory[] = {0, 0xa4, 4, 0, 14,
    '2','P','A','Y','.','S','Y','S','.','D','D','F','0','1', 0};
  Reply reply{};
  R r = apdu(capture, directory, sizeof(directory), reply);
  if (r != R::Ok) { // Not a payment card: nothing to report.
    capture.paymentStatus(reply.statusWord);
    return false;
  }
  r = saveReply(capture, "EMV_PPSE", reply);
  if (r != R::Ok) { capture.issue(r, "EMV_PPSE"); return true; }
  size_t aidSize = 0;
  const uint8_t *aid = findTag(reply.bytes, reply.size, 0x4f, aidSize);
  if (!aid || aidSize < 5 || aidSize > 16) { capture.issue(R::Unsupported, "EMV_PPSE"); return true; }
  uint8_t select[22] = {0, 0xa4, 4, 0, uint8_t(aidSize)};
  memcpy(select + 5, aid, aidSize); // The trailing zero is Le.
  capture.paymentApplication(aid, aidSize);
  r = apdu(capture, select, aidSize + 6, reply);
  if (r == R::Ok) r = saveReply(capture, "EMV_FCI", reply);
  if (r != R::Ok) { capture.issue(r, "EMV_FCI"); return true; }
  // Log Entry: the file holding the card's own list of past transactions, and its size.
  size_t entrySize = 0;
  const uint8_t *entry = findTag(reply.bytes, reply.size, 0x9f4d, entrySize);
  // Without the announcement, try the customary place; a card without a log refuses.
  unsigned logFile = 11, logRecords = 10;
  if (entry && entrySize == 2 && entry[0] >= 1 && entry[0] <= 30) {
    logFile = entry[0];
    logRecords = entry[1];
  }

  char kind[32];
  for (unsigned file = 1; file <= 10; ++file) {
    for (unsigned rec = 1; rec <= 16; ++rec) {
      uint8_t cmd[] = {0, 0xb2, uint8_t(rec), uint8_t((file << 3) | 4), 0};
      r = apdu(capture, cmd, sizeof(cmd), reply);
      if (r == R::Timeout || r == R::Removed || r == R::Internal) {
        capture.issue(r, "EMV_RECORDS");
        return true;
      }
      if (r != R::Ok) break; // The file ends here, or the card keeps it to itself.
      snprintf(kind, sizeof(kind), "EMV_SFI_%02X_R_%u", file, rec);
      r = saveReply(capture, kind, reply);
      if (r != R::Ok) { capture.issue(r, kind); return true; }
    }
  }
  // PIN tries left, transaction counter, the counter at the last online payment.
  for (unsigned rec = 1; rec <= logRecords; ++rec) {
    uint8_t cmd[] = {0, 0xb2, uint8_t(rec), uint8_t((logFile << 3) | 4), 0};
    r = apdu(capture, cmd, sizeof(cmd), reply);
    if (r == R::Timeout || r == R::Removed || r == R::Internal) {
      capture.issue(r, "EMV_LOG");
      return true;
    }
    if (r != R::Ok) break; // Fewer transactions than the file can hold.
    snprintf(kind, sizeof(kind), "EMV_LOG_R_%u", rec);
    r = saveReply(capture, kind, reply);
    if (r != R::Ok) { capture.issue(r, kind); return true; }
  }
  // The last object is the layout of each log record.
  for (uint8_t object : {0x17, 0x36, 0x13, 0x4f}) {
    uint8_t cmd[] = {0x80, 0xca, 0x9f, object, 0};
    if (apdu(capture, cmd, sizeof(cmd), reply) != R::Ok) continue; // Optional on every card.
    snprintf(kind, sizeof(kind), "EMV_DATA_9F%02X", object);
    saveReply(capture, kind, reply);
  }
  return true;
}
} // namespace

void readPublicData(Capture &capture, const Tag &tag) {
  size_t used = 0;
  R r = R::Unsupported;
  switch (tag.protocol) {
    case 1:
      r = type1(capture);
      break;
    case 2:
      r = pages(capture, used);
      capture.issue(r, "T2_PAGE");
      if (used >= 16 && memory[12] == 0xE1 && (memory[13] >> 4) == 1 && !(memory[15] & 0xf0))
        r = readTlv(capture, 16, used, false, true, r == R::Ok ? R::Unsupported : r);
      break;
    case 3:
      r = type3(capture, tag);
      break;
    case 4: {
      bool ndefAbsent = false;
      r = type4(capture, ndefAbsent);
      if ((ndefAbsent || r == R::Ok) && (tag.technology == 0 || tag.technology == 1)) {
        // A trace prints packets as exchanged, so it never asks for payment data.
        if ((mobility(capture) || (!capture.trace && payment(capture))) && ndefAbsent) r = R::Ok;
      }
      capture.issue(r, "T4_FILE");
      break;
    }
    case 6:
      r = blocks(capture, tag, used);
      capture.issue(r, "T5_BLOCK");
      r = type5Ndef(capture, used, r);
      break;
    default:
      break; // Includes MIFARE Classic. Never enter its authenticated reader API.
  }
  capture.issue(r, "NDEF");
  memset(memory, 0, sizeof(memory));
}
