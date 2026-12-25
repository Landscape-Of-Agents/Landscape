// A tiny router, so the fixture needs no dependencies. Handlers are registered by path and found
// at request time; Crane models the registered callbacks as the flow's entries.
const routes = new Map();

const router = {
  post(path, handler) {
    routes.set(`POST ${path}`, handler);
  },
};

function dispatch(method, path, req) {
  const handler = routes.get(`${method} ${path}`);
  return handler ? handler(req) : { ok: false, reason: "no_route" };
}

module.exports = { router, dispatch };
