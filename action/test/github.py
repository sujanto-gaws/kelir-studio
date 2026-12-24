"""A stand-in for the part of GitHub's API the action uses: a pull request's
comments. It keeps them in memory and writes each request, without its token,
as one line of JSON to the log.

    python3 github.py <port file> <log file> <token it accepts> [<who it posts as>]
"""
import json
import re
import sys
from http.server import BaseHTTPRequestHandler, HTTPServer

port_file, log_file, accepted = sys.argv[1:4]
# Who the token posts as. As on GitHub, it may write anybody's comment.
poster = sys.argv[4] if len(sys.argv) > 4 else "github-actions[bot]"
comments = []


class Api(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, status, value):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_any(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode() if length else ""
        signed = self.headers.get("Authorization") == f"Bearer {accepted}"
        with open(log_file, "a") as log:
            log.write(json.dumps({"method": self.command, "path": self.path, "signed": signed}) + "\n")
        if not signed:
            return self.answer(401, {"message": "Bad credentials"})
        listing = re.fullmatch(r"/repos/o/r/issues/7/comments(?:\?per_page=100&page=(\d+))?", self.path)
        one = re.fullmatch(r"/repos/o/r/issues/comments/(\d+)", self.path)
        if listing and self.command == "GET":
            page = int(listing.group(1) or 1)
            return self.answer(200, comments[(page - 1) * 100 : page * 100])
        if listing and self.command == "POST":
            comment = {
                "id": len(comments) + 1,
                "body": json.loads(body)["body"],
                "edits": 0,
                "user": {"login": poster},
            }
            comments.append(comment)
            return self.answer(201, comment)
        if one and self.command == "PATCH":
            comment = comments[int(one.group(1)) - 1]
            if comment.get("locked"):
                return self.answer(403, {"message": "Resource not accessible"})
            comment["body"] = json.loads(body)["body"]
            comment["edits"] += 1
            return self.answer(200, comment)
        # For the tests: what is there now, and comments that were there before.
        if self.path == "/test/comments" and self.command == "GET":
            return self.answer(200, comments)
        if self.path == "/test/comments" and self.command == "POST":
            comments.extend(json.loads(body))
            return self.answer(200, {})
        return self.answer(404, {"message": "Not Found"})

    do_GET = do_POST = do_PATCH = handle_any


server = HTTPServer(("127.0.0.1", 0), Api)
with open(port_file, "w") as f:
    f.write(str(server.server_address[1]))
server.serve_forever()
