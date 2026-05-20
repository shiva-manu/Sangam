import { useState } from "react";
import { api } from "../../lib/tauri";
import { usePeers } from "../../hooks/use-runtime-data";
import { Card, CardHeader, CardTitle } from "../ui/Card";
import { Button } from "../ui/Button";
import { Input } from "../ui/Input";
import type { SubmitTaskArgs } from "../../lib/types";

export function SubmitTaskForm() {
  const peers = usePeers();
  const [numbers, setNumbers] = useState("1,2,3,4,5");
  const [selectedPeer, setSelectedPeer] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [result, setResult] = useState<string | null>(null);

  const handleSubmit = async () => {
    if (!selectedPeer) return;
    setSubmitting(true);
    setResult(null);
    try {
      const parsed = numbers
        .split(",")
        .map((n) => parseInt(n.trim(), 10))
        .filter((n) => !isNaN(n));
      const taskId = await api.submitTask({
        peer_id: selectedPeer,
        task_type: "sum",
        numbers: parsed,
      });
      setResult(`Task submitted: ${taskId}`);
    } catch (e) {
      setResult(`Error: ${e}`);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle>Submit Task</CardTitle>
      </CardHeader>
      <div className="space-y-4">
        <div>
          <label className="text-xs text-ink-muted block mb-1">
            Target Peer
          </label>
          <select
            className="w-full bg-white/[0.03] border border-white/[0.06] rounded-md px-3 py-2 text-sm text-ink"
            value={selectedPeer}
            onChange={(e) => setSelectedPeer(e.target.value)}
          >
            <option value="">Select a peer...</option>
            {peers.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name} ({p.addr})
              </option>
            ))}
          </select>
        </div>

        <div>
          <label className="text-xs text-ink-muted block mb-1">
            Numbers (comma-separated)
          </label>
          <Input
            value={numbers}
            onChange={(e) => setNumbers(e.target.value)}
            placeholder="1,2,3,4,5"
          />
        </div>

        <Button onClick={handleSubmit} disabled={submitting || !selectedPeer}>
          {submitting ? "Submitting..." : "Submit Task"}
        </Button>

        {result && (
          <div className="text-xs font-mono p-2 rounded bg-white/[0.03] border border-white/[0.06] text-ink-muted">
            {result}
          </div>
        )}
      </div>
    </Card>
  );
}
