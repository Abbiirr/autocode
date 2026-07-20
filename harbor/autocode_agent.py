"""Harbor adapter that runs the autocode harness inside a task container.

VC-AC-15: run autocode on a Terminal-Bench subset via the Harbor framework
and compare against a minimal baseline agent (harness lift).

Design:
- setup() bundles the host-built autocode binary together with the glibc
  runtime it was linked against (loader + libc/libm/libgcc) and uploads the
  bundle to /opt/autocode-rt in the container. Task images ship older glibc
  (e.g. Debian 12 / 2.36) than the build host (2.39), so the binary is always
  invoked through the bundled dynamic loader.
- run() resolves the container's default gateway from /proc/net/route (the
  LiteLLM gateway on the host listens on 0.0.0.0:4000, so the compose
  network's gateway IP always reaches it), exports LITELLM_BASE_URL /
  LITELLM_MASTER_KEY, and executes:
      autocode run --workspace <dir> --model <model> --rounds <n> "<instruction>"
  Output is teed to /logs/agent/autocode.txt (mounted into the trial dir).
"""

import os
import re
import shlex
import shutil
import tempfile
from pathlib import Path

from harbor.agents.base import BaseAgent
from harbor.environments.base import BaseEnvironment
from harbor.models.agent.context import AgentContext

_DEFAULT_BINARY = (
    Path(__file__).resolve().parent.parent / "target" / "release" / "autocode"
)

# glibc runtime the binary links against, copied from the build host.
_HOST_RUNTIME_LIBS = [
    "/lib64/ld-linux-x86-64.so.2",
    "/lib/x86_64-linux-gnu/libc.so.6",
    "/lib/x86_64-linux-gnu/libm.so.6",
    "/lib/x86_64-linux-gnu/libgcc_s.so.1",
]

# Some task images ship no CA bundle; autocode's HTTP client panics at startup
# if the system trust store is empty (even for plain-HTTP gateway URLs), so we
# bundle the host's CA file and point SSL_CERT_FILE at it.
_HOST_CA_BUNDLE = "/etc/ssl/certs/ca-certificates.crt"

_RT_DIR = "/opt/autocode-rt"
_LOG_FILE = "autocode.txt"

# Matches autocode's final report line, e.g.
# "rounds=3 tool_calls=3 edits=1 commands=1 tokens=3747(in 3132, out 615) ..."
_TOKENS_RE = re.compile(r"tokens=\d+\(in (\d+), out (\d+)\)")


class AutocodeAgent(BaseAgent):
    def __init__(
        self,
        logs_dir: Path,
        model_name: str | None = None,
        rounds: int = 20,
        binary_path: str | None = None,
        gateway_port: int = 4000,
        **kwargs,
    ):
        super().__init__(logs_dir=logs_dir, model_name=model_name, **kwargs)
        self._rounds = int(rounds)
        self._binary_path = Path(binary_path) if binary_path else _DEFAULT_BINARY
        self._gateway_port = int(gateway_port)

    @staticmethod
    def name() -> str:
        return "autocode"

    def version(self) -> str:
        return "0.1"

    def _container_model(self) -> str:
        # Harbor conventionally uses provider/model; autocode talks straight
        # to the LiteLLM gateway, which only wants the bare model id.
        if self.model_name and "/" in self.model_name:
            return self.model_name.split("/", 1)[1]
        return self.model_name or "terminal_bench"

    async def setup(self, environment: BaseEnvironment) -> None:
        if not self._binary_path.is_file():
            raise FileNotFoundError(f"autocode binary not found: {self._binary_path}")

        with tempfile.TemporaryDirectory(prefix="autocode-rt-") as tmp:
            bundle = Path(tmp) / "autocode-rt"
            bundle.mkdir()
            shutil.copy2(self._binary_path, bundle / "autocode")
            for lib in _HOST_RUNTIME_LIBS:
                shutil.copy2(lib, bundle / Path(lib).name)
            shutil.copy2(_HOST_CA_BUNDLE, bundle / "ca-certificates.crt")
            await environment.upload_dir(source_dir=bundle, target_dir=_RT_DIR)

        await environment.exec(
            command=f"chmod -R a+rx {_RT_DIR}", user="root", timeout_sec=60
        )

    async def run(
        self,
        instruction: str,
        environment: BaseEnvironment,
        context: AgentContext,
    ) -> None:
        master_key = os.environ.get("LITELLM_MASTER_KEY", "")
        model = self._container_model()
        task = shlex.quote(instruction)

        script = (
            # Resolve the host (docker network gateway) from /proc/net/route.
            'gw_hex=$(awk \'$2=="00000000" {print $3; exit}\' /proc/net/route); '
            'gw=$(printf "%d.%d.%d.%d" "$((0x${gw_hex:6:2}))" "$((0x${gw_hex:4:2}))" '
            '"$((0x${gw_hex:2:2}))" "$((0x${gw_hex:0:2}))"); '
            f"export LITELLM_BASE_URL=http://$gw:{self._gateway_port}; "
            f"export SSL_CERT_FILE={_RT_DIR}/ca-certificates.crt; "
            # Work in /app when the task defines it, otherwise a scratch dir.
            'ws=/app; [ -d "$ws" ] || { ws=/work; mkdir -p "$ws"; }; '
            f"{_RT_DIR}/ld-linux-x86-64.so.2 --library-path {_RT_DIR} "
            f'{_RT_DIR}/autocode run --workspace "$ws" --model {shlex.quote(model)} '
            f"--rounds {self._rounds} {task} "
            f"2>&1 | tee /logs/agent/{_LOG_FILE}"
        )

        result = await environment.exec(
            command=script,
            env={"LITELLM_MASTER_KEY": master_key},
        )

        context.metadata = {"exit_code": result.return_code, "model": model}
        self._populate_tokens(context)

    def _populate_tokens(self, context: AgentContext) -> None:
        log_path = self.logs_dir / _LOG_FILE
        if not log_path.exists():
            return
        matches = _TOKENS_RE.findall(log_path.read_text(errors="replace"))
        if matches:
            context.n_input_tokens = sum(int(m[0]) for m in matches)
            context.n_output_tokens = sum(int(m[1]) for m in matches)
