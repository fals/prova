// Review model of a change (prova-review worked example).
//
// The change under review restores accepted sockets after a live migration:
// at checkpoint each socket records its replacement address, at restore the
// code looks the replacement up again.
//
// Contract (agreed with the human before judging the code):
//   every restored socket gets the replacement recorded for its own
//   connection, identified by peer IP AND peer port; never another one's.
//
// What the diff does (read from the changed lines): the lookup at restore
// matches recorded entries by peer IP only. `restoreVia(p, q)` models that:
// socket p receives the entry recorded for q, and the code allows any q with
// the same peer IP. The model is of the change as written, so a violation of
// `ownReplacement` is a candidate finding, to be replayed through the real
// code before it is reported.
//
//   quint typecheck migration.qnt
//   quint test migration.qnt                                   # controls and counterexample
//   quint run migration.qnt --invariant ownReplacement --max-steps 10 --max-samples 1000
//                                    # finds it at random; prints --seed and --backend to reproduce
//   quint run migration.qnt --step stepFixed --invariant ownReplacement --max-steps 10 --max-samples 1000
//                                    # the fixed lookup: no violation, so the contract can be met
module migration {
  type Peer = { ip: str, port: int }

  // Concrete identities from the project's fixtures, not aliases.
  pure val A: Peer = { ip: "192.168.4.10", port: 38222 }
  pure val B: Peer = { ip: "192.168.4.10", port: 38223 } // same IP as A, other port
  pure val C: Peer = { ip: "192.168.4.11", port: 38222 } // other IP, same port as A
  pure val PEERS: Set[Peer] = Set(A, B, C)
  pure val ADDRS: Set[str] = Set("192.168.4.26", "192.168.4.53")

  var recorded: Peer -> str // replacement each socket recorded at checkpoint
  var restored: Peer -> str // replacement each socket got at restore

  // Contract: a restored socket has its own recorded replacement.
  val ownReplacement: bool =
    restored.keys().forall(p => recorded.keys().contains(p) and restored.get(p) == recorded.get(p))

  action init = all { recorded' = Map(), restored' = Map() }

  action recordAs(p: Peer, a: str): bool = all {
    not(recorded.keys().contains(p)),
    recorded' = recorded.put(p, a),
    restored' = restored,
  }

  // The diff's lookup: any recorded entry with the same peer IP.
  action restoreVia(p: Peer, q: Peer): bool = all {
    recorded.keys().contains(p),
    not(restored.keys().contains(p)),
    recorded.keys().contains(q),
    q.ip == p.ip,
    restored' = restored.put(p, recorded.get(q)),
    recorded' = recorded,
  }

  // A lookup by peer IP and port: what the contract asks for. Used only by
  // the safe controls, to show the contract is satisfiable and the model is
  // not failing for its own reasons.
  action restoreExact(p: Peer): bool = restoreVia(p, p)

  action stepFixed = {
    nondet p = PEERS.oneOf()
    nondet a = ADDRS.oneOf()
    any { recordAs(p, a), restoreExact(p) }
  }

  action step = {
    nondet p = PEERS.oneOf()
    nondet q = PEERS.oneOf()
    nondet a = ADDRS.oneOf()
    any { recordAs(p, a), restoreVia(p, q) }
  }

  // Safe control: peers with distinct IPs. The change must pass here, or the
  // model (not the code) is wrong and nothing it reports counts.
  run distinctIpsControlTest =
    init.then(recordAs(A, "192.168.4.26")).then(recordAs(C, "192.168.4.53"))
      .then(restoreVia(A, A)).then(restoreVia(C, C))
      .then(all { assert(ownReplacement), recorded' = recorded, restored' = restored })

  // Safe control: the same input as the counterexample, with the lookup the
  // contract asks for. It passes, so the property is not wrong about this input.
  run sameIpFixedLookupControlTest =
    init.then(recordAs(A, "192.168.4.26")).then(recordAs(B, "192.168.4.53"))
      .then(restoreExact(A)).then(restoreExact(B))
      .then(all { assert(ownReplacement), recorded' = recorded, restored' = restored })

  // Counterexample: A and B share a peer IP, A gets B's replacement.
  // Expected 192.168.4.10:38222 -> 192.168.4.26, got 192.168.4.53.
  run sharedIpCounterexampleTest =
    init.then(recordAs(A, "192.168.4.26")).then(recordAs(B, "192.168.4.53"))
      .then(restoreVia(A, B))
      .then(all {
        assert(not(ownReplacement)),
        assert(restored.get(A) == "192.168.4.53"),
        assert(recorded.get(A) == "192.168.4.26"),
        recorded' = recorded, restored' = restored,
      })
}
