#include "rtsp.h"

#include <arpa/inet.h>

#include <algorithm>
#include <cstdlib>
#include <cstring>

#include "http.h"

namespace hemu {

static const int kTimeout = 10000;
// Fits the packets of most networks, also through a tunnel
static const int kPacketSize = 1024;
static const int kAudioMilliseconds = 5;
static const int kEncryptControl = 1, kEncryptAudio = 4;

static std::string header(const std::string& head, const std::string& name) {
  auto lower = [](std::string text) {
    std::transform(text.begin(), text.end(), text.begin(), [](char c) { return c >= 'A' && c <= 'Z' ? c + 32 : c; });
    return text;
  };
  size_t at = lower(head).find("\r\n" + lower(name) + ":");
  if (at == std::string::npos) return "";
  at += name.size() + 3;
  while (at < head.size() && head[at] == ' ') ++at;
  return head.substr(at, head.find("\r\n", at) - at);
}

struct Reply {
  std::string head, body;
};

static Result<Reply> ask(const Launched& launched, int number, const std::string& method, const std::string& target,
                         const std::string& headers, const std::string& body) {
  auto failed = [&] { return Result<Reply>::failed("The server does not start the stream (" + method + ")"); };
  char address[INET_ADDRSTRLEN];
  inet_ntop(AF_INET, &launched.address.sin_addr, address, sizeof address);
  const std::string host = std::string(address) + ":" + std::to_string(launched.rtsp_port);
  std::string text = method + " " + (target.empty() ? "rtsp://" + host : target) + " RTSP/1.0\r\nCSeq: " +
                     std::to_string(number) + "\r\nX-GS-ClientVersion: 14\r\nHost: " + host + "\r\n" + headers;
  if (!body.empty()) text += "Content-type: application/sdp\r\nContent-length: " + std::to_string(body.size()) + "\r\n";
  text += "\r\n" + body;

  // Each in a connection of its own
  Tcp tcp;
  if (!tcp.connect(launched.address, kTimeout) ||
      !tcp.send(reinterpret_cast<const uint8_t*>(text.data()), text.size(), kTimeout)) {
    return failed();
  }
  Bytes data;
  uint8_t part[2048];
  Response response;
  while (data.size() < 64 * 1024) {
    int got = tcp.receive(part, sizeof part, kTimeout);
    if (got < 0) return failed();
    data.insert(data.end(), part, part + got);
    if (got > 0) {
      // A short answer has no length, and not all servers end the connection
      static const char end[] = "\r\n\r\n";
      auto head_end = std::search(data.begin(), data.end(), end, end + 4);
      if (head_end == data.end()) continue;
      const std::string head(data.begin(), head_end + 2);
      if (!parse_response(data, method != "DESCRIBE" && header(head, "Content-Length").empty(), response)) continue;
    } else if (!parse_response(data, true, response)) {
      return failed();
    }
    if (response.status != 200) return failed();
    const std::string all(data.begin(), data.end());
    return Reply{all.substr(0, all.find("\r\n\r\n") + 2), std::string(response.body.begin(), response.body.end())};
  }
  return failed();
}

static Address stream_address(const Launched& launched, const Reply& reply, uint16_t usual) {
  const std::string transport = header(reply.head, "Transport");
  const size_t at = transport.find("server_port=");
  Address address = launched.address;
  const int port = at == std::string::npos ? 0 : atoi(transport.c_str() + at + 12);
  address.sin_port = htons(port > 0 ? uint16_t(port) : usual);
  return address;
}

Result<Agreement> agree(const Launched& launched, const VideoMode& mode, int kilobits) {
  auto failed = [](const std::string& why) { return Result<Agreement>::failed(why); };
  Agreement agreement;
  agreement.packet_size = kPacketSize;
  agreement.audio_milliseconds = kAudioMilliseconds;
  int number = 0;
  auto reply = ask(launched, ++number, "OPTIONS", "", "", "");
  if (!reply) return failed(reply.error);
  reply = ask(launched, ++number, "DESCRIBE", "", "Accept: application/sdp\r\n", "");
  if (!reply) return failed(reply.error);
  const std::string supported = "x-ss-general.encryptionSupported:";
  const size_t at = reply.value.body.find(supported);
  int encryption = at == std::string::npos ? 0 : atoi(reply.value.body.c_str() + at + supported.size());
  encryption &= kEncryptControl | kEncryptAudio;
  if (!(encryption & kEncryptControl)) return failed("The server is too old: it does not encrypt what you press");
  agreement.audio_encrypted = encryption & kEncryptAudio;

  // The server gives a session with the first one, which the others repeat
  std::string session;
  auto setup = [&](const std::string& stream, uint16_t usual, Address& address) {
    const std::string headers =
        (session.empty() ? "" : "Session: " + session + "\r\n") + "Transport: unicast;X-GS-ClientPort=50000-50001\r\n";
    auto answer = ask(launched, ++number, "SETUP", "streamid=" + stream, headers, "");
    if (!answer) return answer;
    if (session.empty()) {
      session = header(answer.value.head, "Session");
      session = session.substr(0, session.find(';'));
    }
    address = stream_address(launched, answer.value, usual);
    return answer;
  };
  reply = setup("audio/0/0", 48000, agreement.audio);
  if (!reply) return failed(reply.error);
  agreement.audio_password = header(reply.value.head, "X-SS-Ping-Payload");
  reply = setup("video/0/0", 47998, agreement.video);
  if (!reply) return failed(reply.error);
  agreement.video_password = header(reply.value.head, "X-SS-Ping-Payload");
  reply = setup("control/13/0", 47999, agreement.control);
  if (!reply) return failed(reply.error);
  agreement.control_password = uint32_t(strtoul(header(reply.value.head, "X-SS-Connect-Data").c_str(), nullptr, 10));

  std::string wishes = "v=0\r\no=hemulator 0 14 IN IPv4 0.0.0.0\r\ns=Hemulator\r\n";
  auto wish = [&](const std::string& name, int value) {
    wishes += "a=" + name + ":" + std::to_string(value) + " \r\n";
  };
  wish("x-nv-video[0].clientViewportWd", mode.width);
  wish("x-nv-video[0].clientViewportHt", mode.height);
  wish("x-nv-video[0].maxFPS", mode.fps);
  wish("x-nv-video[0].packetSize", kPacketSize);
  wish("x-nv-video[0].rateControlMode", 4);
  wish("x-nv-video[0].timeoutLengthMs", 7000);
  wish("x-nv-video[0].framesWithInvalidRefThreshold", 0);
  wish("x-nv-video[0].initialBitrateKbps", kilobits);
  wish("x-nv-video[0].initialPeakBitrateKbps", kilobits);
  wish("x-nv-video[0].maxNumReferenceFrames", 1);
  wish("x-nv-video[0].videoEncoderSlicesPerFrame", 1);
  wish("x-nv-video[0].dynamicRangeMode", 0);
  // BT.709 with the range of TV
  wish("x-nv-video[0].encoderCscMode", 2);
  wish("x-nv-vqos[0].bw.minimumBitrateKbps", kilobits);
  wish("x-nv-vqos[0].bw.maximumBitrateKbps", kilobits);
  wish("x-ml-video.configuredBitrateKbps", kilobits);
  wish("x-nv-vqos[0].fec.enable", 1);
  wish("x-nv-vqos[0].fec.minRequiredFecPackets", 2);
  // H.264
  wish("x-nv-vqos[0].bitStreamFormat", 0);
  wish("x-nv-clientSupportHevc", 0);
  wish("x-nv-audio.surround.numChannels", 2);
  wish("x-nv-audio.surround.channelMask", 3);
  wish("x-nv-audio.surround.enable", 0);
  wish("x-nv-audio.surround.AudioQuality", 0);
  wish("x-nv-aqos.packetDuration", kAudioMilliseconds);
  wish("x-nv-general.featureFlags", 135);
  wish("x-ml-general.featureFlags", 0);
  wish("x-ss-general.encryptionEnabled", encryption);
  wishes += "t=0 0\r\nm=video " + std::to_string(ntohs(agreement.video.sin_port)) + "  \r\n";
  const std::string headers = session.empty() ? "" : "Session: " + session + "\r\n";
  reply = ask(launched, ++number, "ANNOUNCE", "streamid=control/13/0", headers, wishes);
  if (!reply) return failed(reply.error);
  return agreement;
}

Result<bool> start_streams(const Launched& launched) {
  auto reply = ask(launched, 8, "PLAY", "/", "", "");
  return reply ? Result<bool>(true) : Result<bool>::failed(reply.error);
}

}  // namespace hemu
