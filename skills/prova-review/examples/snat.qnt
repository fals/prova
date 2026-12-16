// Review model of a change (prova-review worked example).
//
// The change under review adds source-port preservation to a NAT gateway:
// outbound flows from private hosts share one public address, 203.0.113.7,
// and each flow gets a public port. Replies to 203.0.113.7:<port> go to the
// flow that owns the port.
//
// Contract (agreed with the human before judging the code):
//   at any time, a public port belongs to at most one open flow, so every
//   reply reaches the host that opened the connection.
//
// What the diff does (read from the changed lines): a new flow keeps its
// private source port as its public port, without checking whether another
// open flow already uses it. `openPreserve` models that. The model is of the
// change as written, so a violation of `onePortOneFlow` is a candidate
// finding, to be replayed through the real code before it is reported.
//
//   quint typecheck snat.qnt
//   quint test snat.qnt                                     # controls and counterexample
//   quint run snat.qnt --invariant onePortOneFlow --max-steps 10 --max-samples 1000
//                                    # finds it at random; prints --seed and --backend to reproduce
//   quint run snat.qnt --step stepFixed --invariant onePortOneFlow --max-steps 10 --max-samples 1000
//                                    # a free-port allocator: no violation, so the contract can be met
module snat {
  type Flow = { ip: str, port: int } // private source of an outbound flow

  // Concrete identities, as in the project's fixtures (RFC 1918 and RFC 5737).
  pure val A: Flow = { ip: "10.0.0.5", port: 40000 }
  pure val B: Flow = { ip: "10.0.0.6", port: 40000 } // other host, same source port as A
  pure val C: Flow = { ip: "10.0.0.6", port: 40001 }
  pure val FLOWS: Set[Flow] = Set(A, B, C)
  pure val PORTS: Set[int] = Set(40000, 40001, 40002) // public ports of 203.0.113.7

  var nat: Flow -> int // open flow to its public port

  // Contract: no two open flows share a public port.
  val onePortOneFlow: bool =
    nat.keys().forall(f => nat.keys().forall(g => f == g or nat.get(f) != nat.get(g)))

  // The flows a reply to 203.0.113.7:<port> could be delivered to.
  def owners(port: int): Set[Flow] = nat.keys().filter(f => nat.get(f) == port)

  action init = nat' = Map()

  // The diff: the public port is the private source port, unchecked.
  action openPreserve(f: Flow): bool = all {
    not(nat.keys().contains(f)),
    nat' = nat.put(f, f.port),
  }

  // What the contract asks for: any public port no open flow uses.
  action openFree(f: Flow, port: int): bool = all {
    not(nat.keys().contains(f)),
    PORTS.contains(port),
    not(nat.keys().exists(g => nat.get(g) == port)),
    nat' = nat.put(f, port),
  }

  action close(f: Flow): bool = all {
    nat.keys().contains(f),
    nat' = nat.keys().exclude(Set(f)).mapBy(g => nat.get(g)),
  }

  action step = {
    nondet f = FLOWS.oneOf()
    any { openPreserve(f), close(f) }
  }

  action stepFixed = {
    nondet f = FLOWS.oneOf()
    nondet port = PORTS.oneOf()
    any { openFree(f, port), close(f) }
  }

  // Safe control: distinct source ports. The change must pass here, or the
  // model (not the code) is wrong and nothing it reports counts.
  run distinctPortsControlTest =
    init.then(openPreserve(A)).then(openPreserve(C))
      .then(all { assert(onePortOneFlow), nat' = nat })

  // Safe control: the same input as the counterexample, with a free-port
  // allocator. It passes, so the property is not wrong about this input.
  run samePortFreeAllocatorControlTest =
    init.then(openFree(A, 40000)).then(openFree(B, 40002))
      .then(all { assert(onePortOneFlow), assert(owners(40000) == Set(A)), nat' = nat })

  // Mutation family "recreated identity": 10.0.0.5:40000 closes, 10.0.0.6
  // takes 40000, then 10.0.0.5:40000 opens again.
  // Expected: the reopened flow gets a free port. Actual: 40000 again.
  run recreatedFlowCounterexampleTest =
    init.then(openPreserve(A)).then(close(A)).then(openPreserve(B)).then(openPreserve(A))
      .then(all {
        assert(not(onePortOneFlow)),
        assert(owners(40000) == Set(A, B)),
        nat' = nat,
      })

  // Counterexample: two hosts open flows from source port 40000.
  // Expected: 203.0.113.7:40000 owned by 10.0.0.5:40000 only.
  // Actual: owned by 10.0.0.5:40000 and 10.0.0.6:40000; 10.0.0.6's replies
  // can be delivered to 10.0.0.5.
  run samePortCounterexampleTest =
    init.then(openPreserve(A)).then(openPreserve(B))
      .then(all {
        assert(not(onePortOneFlow)),
        assert(owners(40000) == Set(A, B)),
        nat' = nat,
      })
}
