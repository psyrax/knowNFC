#pragma once
#include <Arduino.h>

enum class Result {
  Ok, NoTag, MultipleTags, Removed, Denied, Unsupported, Timeout, Limit, Internal, EndOfMemory
};

struct Tag {
  uint8_t protocol, technology, interfaceId;
  uint8_t uid[10], uidSize;
  uint8_t atqa[2], sak, ats[32], atsSize;
  bool hasAtqa, hasSak;
  uint8_t sensb[32], sensbSize, attrib[32], attribSize;
};

struct Reply {
  uint8_t bytes[258]; // A full short APDU answer: 256 bytes and SW1/SW2.
  size_t size;
  uint16_t statusWord;
};

struct Capture {
  uint32_t id, started, total;
  bool partial;
  bool trace; // Print every NCI packet exchanged with the controller.
  void issue(Result reason, const char *kind);
  Result data(const char *kind, uint32_t offset, const uint8_t *bytes, size_t size);
  void identity(const Tag &tag);
  void ndefFailure(const char *stage, uint16_t statusWord);
  void mobilityApplication(uint16_t statusWord, const uint8_t *aid, size_t size);
  void paymentStatus(uint16_t statusWord);
  void paymentApplication(const uint8_t *aid, size_t size);
  bool expired() const { return uint32_t(millis() - started) >= 12000; }
};

bool prepareRadio();
Result detectTag(const Capture &capture, Tag &tag);
void powerDownRadio();
Result exchange(const Capture &capture, const uint8_t *command, size_t length, Reply &reply);
void readPublicData(Capture &capture, const Tag &tag);
