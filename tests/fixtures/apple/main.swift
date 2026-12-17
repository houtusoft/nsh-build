import UIKit

let result = nsh_probe_first() + nsh_probe_second()
precondition(result == 42)
print("nsh probes = \(result)")
