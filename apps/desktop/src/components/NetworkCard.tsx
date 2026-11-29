/**
 * « Visible sur le réseau » : ouvre le moteur aux autres postes du réseau local
 * (Nino, téléphone, télécommande), annoncé en Bonjour, avec le jeton du studio.
 * Désactivé par défaut et à chaque lancement : l'opérateur l'active quand il en a besoin.
 */

import { type NetworkAccess, StudioErrorCode, SuiteError } from "@suite-media/client";
import { useCallback, useEffect, useState } from "react";
import { useStudio } from "../studio/StudioContext";

/** Libellé d'une erreur de `SetNetworkAccess`. */
export function describeNetworkError(e: unknown): string {
  if (e instanceof SuiteError) {
    switch (e.code) {
      case StudioErrorCode.TokenRequired:
        return "Ce studio n'a pas de jeton : impossible de l'ouvrir au réseau sans authentification.";
      case StudioErrorCode.Forbidden:
        return "Seul le poste qui fait tourner le studio peut changer son accès réseau.";
      case StudioErrorCode.NetworkFixed:
        return "Le studio a été lancé ouvert au réseau : l'accès est permanent.";
      default:
        return e.message;
    }
  }
  return String(e);
}

async function copy(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

/** Carte « Réseau », affichée sous les sorties (rien si le moteur ne connaît pas `studio.network`). */
export function NetworkCard() {
  const { client, connection, info, token, notify } = useStudio();
  const [access, setAccess] = useState<NetworkAccess | null>(null);
  const [busy, setBusy] = useState(false);
  const [showToken, setShowToken] = useState(false);
  const supported = !!info?.capabilities?.includes("studio.network");
  const offline = connection !== "connected";

  useEffect(() => {
    if (offline || !supported) return;
    let alive = true;
    client
      .call("GetNetworkAccess")
      .then((a) => alive && setAccess(a))
      .catch(() => alive && setAccess(null));
    const off = client.subscribe("NetworkAccessChanged", (data) => setAccess(data));
    return () => {
      alive = false;
      off();
    };
  }, [client, offline, supported]);

  const toggle = useCallback(async () => {
    if (!access) return;
    setBusy(true);
    try {
      setAccess(await client.call("SetNetworkAccess", { visible: !access.visible }));
    } catch (e) {
      notify("error", describeNetworkError(e));
    }
    setBusy(false);
  }, [access, client, notify]);

  const copyText = useCallback(
    async (text: string, what: string) => {
      notify("info", (await copy(text)) ? `${what} copié.` : `Copie impossible : ${text}`);
    },
    [notify],
  );

  if (!supported || !access) return null;
  const visible = access.visible;

  return (
    <div className={`output-card network-card${visible ? " active" : ""}`}>
      <label className="network-switch">
        <input
          type="checkbox"
          role="switch"
          checked={visible}
          disabled={offline || busy || access.fixed}
          onChange={() => void toggle()}
        />
        <span>
          <strong>Visible sur le réseau</strong>
          <span className="muted small">
            {visible
              ? `Annoncé${access.announced ? " en Bonjour" : ""} sous « ${access.name} »`
              : "Nino, un téléphone ou un autre poste pourront trouver ce studio et s'y connecter avec le jeton."}
          </span>
        </span>
      </label>
      {visible && (
        <div className="network-details">
          {access.urls.length === 0 && <span className="muted small">Aucune adresse réseau trouvée sur ce poste.</span>}
          {access.urls.map((u) => (
            <div key={u} className="network-row">
              <span className="mono">{u}</span>
              <button type="button" className="button small ghost" onClick={() => void copyText(u, "Adresse")}>
                Copier
              </button>
            </div>
          ))}
          {token && (
            <div className="network-row">
              <span className="mono network-token">
                <span className="muted">Jeton </span>
                {showToken ? token : "•".repeat(12)}
              </span>
              <button type="button" className="button small ghost" onClick={() => setShowToken((v) => !v)}>
                {showToken ? "Masquer" : "Afficher"}
              </button>
              <button type="button" className="button small ghost" onClick={() => void copyText(token, "Jeton")}>
                Copier
              </button>
            </div>
          )}
          <span className="muted small">Le jeton change à chaque lancement de l'app.</span>
        </div>
      )}
    </div>
  );
}
