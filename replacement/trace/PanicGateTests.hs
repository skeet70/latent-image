-- | The no-panic gate against a linked fixture image (`panic-gate-fixture.rs`): the trace's
-- normal-operation entries pass, a function that indexes out of range fails, and so does an entry
-- that reaches it.
module Main (main) where

import qualified ArmElf as E
import Control.Monad (unless, when)
import qualified Data.ByteString as B
import Data.IORef
import Replacement.Trace.PanicGate
import System.Environment (getArgs)
import System.Exit (exitFailure)

main :: IO ()
main = do
  [elfPath] <- getArgs
  elf <- B.readFile elfPath >>= either fail pure . E.parseElf
  failures <- newIORef (0 :: Int)
  let check name ok = unless ok (putStrLn ("FAIL " ++ name) >> modifyIORef' failures (+ 1))
      linked result label = any (\(l, names) -> l == label && not (null names)) (gateRoots result)
      normal = panicGate elf (normalEntries ++ [exactEntry "fixture_normal"])
      panics = panicGate elf [exactEntry "fixture_panics"]
      entry = panicGate elf [exactEntry "fixture_entry"]
      nothing = panicGate elf [exactEntry "no_such_symbol"]
  check "the trace's normal-operation entries reach no panic and leave no transfer unfollowed"
    (gatePassed normal && null (gatePanics normal) && null (gateIndirect normal))
  check "the census, count, record, storage and budgeted entries are linked and walked"
    (all (linked normal) ["xm1_trace::dispatched", "xm1_trace::count", "xm1_trace::storage_untrusted", "xm1_trace::Budgeted::persist_refused_from", "xm1_trace::target::refresh_stack_marks"]
      && gateReached normal > 10)
  check "an out-of-range index reaches the panic handler, and the gate fails with the path"
    (not (gatePassed panics)
      && any (\r -> take 1 (reachedPath r) == ["fixture_panics"] && isPanicSink (reachedName r)) (gatePanics panics))
  check "an entry that calls it fails too"
    (not (gatePassed entry) && any (\r -> "fixture_panics" `elem` reachedPath r) (gatePanics entry))
  check "a gate whose entries link nothing fails"
    (not (gatePassed nothing) && gateMissing nothing == ["no_such_symbol"])
  check "panic sinks are core::panicking, rust_begin_unwind and rb_unit_panic*"
    (all isPanicSink ["_RNvNtCs1_4core9panicking18panic_bounds_check", "_ZN4core9panicking9panic_fmt17h0E", "rust_begin_unwind", "rb_unit_panic_park"]
      && not (any isPanicSink ["_RNvCs1_9xm1_trace10dispatched", "xm1_trace_panic"]))
  count <- readIORef failures
  when (count > 0) exitFailure
  putStrLn "panic gate tests passed"
