import { useState } from "react";
import { asAgentError, checkUpdate, installUpdate, type UpdateInfo } from "../api";

type State =
  | { k: "idle" }
  | { k: "checking" }
  | { k: "current" }
  | { k: "available"; info: UpdateInfo }
  | { k: "installing"; info: UpdateInfo }
  | { k: "error"; message: string };

export function UpdateControl() {
  const [s, setS] = useState<State>({ k: "idle" });

  const check = async () => {
    setS({ k: "checking" });
    try {
      const info = await checkUpdate();
      setS(info ? { k: "available", info } : { k: "current" });
    } catch (e) {
      setS({ k: "error", message: asAgentError(e).message });
    }
  };

  const install = async (info: UpdateInfo) => {
    setS({ k: "installing", info });
    try {
      await installUpdate();
    } catch (e) {
      setS({ k: "error", message: asAgentError(e).message });
    }
  };

  switch (s.k) {
    case "idle":
      return (
        <button className="text-btn update-btn" onClick={() => void check()}>
          Check for updates
        </button>
      );
    case "checking":
      return <div className="update-line">Checking for updates…</div>;
    case "current":
      return (
        <div className="update-line">
          Up to date{" "}
          <button className="text-btn update-btn" onClick={() => void check()}>
            Check again
          </button>
        </div>
      );
    case "available":
      return (
        <div className="update-line available">
          <span>Version {s.info.version} is available</span>
          <button className="btn primary update-install" onClick={() => void install(s.info)}>
            Install and restart
          </button>
        </div>
      );
    case "installing":
      return (
        <div className="update-line" role="status">
          Installing {s.info.version}… the app restarts when it is done.
        </div>
      );
    case "error":
      return (
        <div className="update-line bad" role="alert">
          <span title={s.message}>Could not check for updates.</span>{" "}
          <button className="text-btn update-btn" onClick={() => void check()}>
            Try again
          </button>
        </div>
      );
  }
}
