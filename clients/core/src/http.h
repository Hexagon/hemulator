// The requests to a server: HTTP, and HTTPS with the certificates of both sides.
#pragma once

#include "crypto.h"
#include "net.h"

namespace hemu {

struct Response {
  int status = 0;
  Bytes body;
};

// Without TLS
Result<Response> get(const Address& address, const std::string& target, int timeout_ms);

// The server must have `server_certificate` (PEM). It does not matter who signed it.
Result<Response> get_secure(const Address& address, const std::string& target, int timeout_ms,
                            const Identity& identity, const std::string& server_certificate);

// The text in the first <name>, without entities. Empty if there is none.
std::string xml_value(const std::string& xml, const std::string& name);
// The insides of all <name>
std::vector<std::string> xml_parts(const std::string& xml, const std::string& name);
// The value of an attribute of the first element with it
std::string xml_attribute(const std::string& xml, const std::string& name);

// The answer so far: true when all of it is there. Public for the tests.
bool parse_response(const Bytes& data, bool ended, Response& out);

}  // namespace hemu
