{-# LANGUAGE OverloadedStrings #-}
-- | The trace's no-panic gate: a static walk over a linked ARM ELF's direct call graph from the
-- trace's normal-operation entries. It fails when any entry reaches a panic sink (`core::panicking`,
-- `rust_begin_unwind`, `rb_unit_panic*`) or when a reached function makes a transfer the walk cannot
-- follow (a register call or jump, a loaded or computed branch). The terminal record paths
-- (`panic_record`, `xm1_trace_panic`) are exempt: they are not entries.
module Replacement.Trace.PanicGate
  ( Entry (..), GateResult (..), Reached (..)
  , normalEntries, exactEntry, isPanicSink, panicGate, gatePassed, gateJson
  ) where

import qualified A32
import qualified ArmElf as E
import Data.Aeson (Value, object, (.=))
import Data.Bits (rotateR, shiftR, (.&.))
import Data.List (intercalate, isInfixOf, isPrefixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Maybe (isNothing)
import Data.Word (Word32)
import Numeric (showHex)
import qualified StackWalk as W

-- | An entry: a label and the symbol names it matches (every function symbol it matches is a root).
data Entry = Entry { entryLabel :: String, entryMatches :: String -> Bool }

-- | An entry naming one symbol exactly.
exactEntry :: String -> Entry
exactEntry name = Entry name (== name)

-- | The length-prefixed identifiers of a Rust path, as legacy (`_ZN`) and v0 (`_R`) manglings
-- both spell them.
encoded :: [String] -> String
encoded segments = concat [show (length s) ++ s | s <- segments]

mangled :: String -> Bool
mangled name = "_R" `isPrefixOf` name || "_ZN" `isPrefixOf` name

-- | A function at `xm1_trace::path`: the crate and the path contiguous.
crateEntry :: [String] -> Entry
crateEntry segments = Entry (intercalate "::" ("xm1_trace" : segments)) (\name -> mangled name && encoded ("xm1_trace" : segments) `isInfixOf` name)

-- | A method of `xm1_trace::Budgeted`: v0 may refer back to the crate, so only the self type and the
-- method are contiguous.
budgetedEntry :: String -> Entry
budgetedEntry method = Entry ("xm1_trace::Budgeted::" ++ method)
  (\name -> mangled name && encoded ["xm1_trace"] `isInfixOf` name && encoded ["Budgeted", method] `isInfixOf` name)

-- | Every entry that runs in normal operation: the public record, count, census and milestone
-- entries, the budgeted sites, the core and mode queries, preparation, hook installation, the mark
-- refresh, the C entries, and the exception hook's recorder.
normalEntries :: [Entry]
normalEntries =
  map (crateEntry . pure)
    [ "record", "count", "milestone", "dispatched", "storage_untrusted", "retained_enter", "retained_return", "peer_post"
    , "peer_refused", "kernel_post", "persist_refused", "halt", "heap_refusal", "completion_timeout" ]
    ++ map (\name -> crateEntry ["target", name])
         ["current_core", "mode_context", "registers", "prepare", "install_exception_hooks", "refresh_stack_marks"]
    ++ map budgetedEntry ["record", "persist_refused", "persist_refused_from", "halt"]
    ++ map exactEntry ["xm1_trace_record", "xm1_trace_count", "xm1_trace_storage_untrusted", "xm1_trace_exception"]

-- | A function whose reach is a panic.
isPanicSink :: String -> Bool
isPanicSink name =
  "4core9panicking" `isInfixOf` name || "core::panicking" `isInfixOf` name
    || "rust_begin_unwind" `isInfixOf` name || "rb_unit_panic" `isInfixOf` name

data Function = Function { functionName :: String, functionStart, functionEnd :: Word32 }

data Reached = Reached { reachedName :: String, reachedPath :: [String] }

data GateResult = GateResult
  { gateRoots :: [(String, [String])]
  , gateMissing :: [String]
  , gateReached :: Int
  , gatePanics :: [Reached]
  , gateIndirect :: [(String, Word32, String)]
  , gateExternal :: [Word32]
  }

-- | No panic reached, no transfer left unfollowed, and at least one entry linked.
gatePassed :: GateResult -> Bool
gatePassed result = null (gatePanics result) && null (gateIndirect result) && any (not . null . snd) (gateRoots result)

-- | Walks the direct calls and tail jumps from every symbol the entries match.
panicGate :: E.Elf -> [Entry] -> GateResult
panicGate elf entries = GateResult roots missing (M.size visited) panics indirect (S.toList external)
  where
    functions =
      [ Function (E.symbolName s) (E.symbolValue s) (E.symbolValue s + E.symbolSize s)
      | s <- E.elfSymbols elf, E.symbolKind s == E.FunctionSymbol, E.symbolSize s > 0, E.symbolSection s /= E.Undefined ]
    byStart = M.fromList [(functionStart f, f) | f <- functions]
    owner target = case M.lookupLE target byStart of
      Just (_, f) | target < functionEnd f -> Just f
      _ -> Nothing
    dataMap = M.fromList [(E.symbolValue s, take 2 (E.symbolName s) == "$d") | s <- E.elfSymbols elf, take 2 (E.symbolName s) `elem` ["$a", "$d"]]
    isData address = maybe False snd (M.lookupLE address dataMap)
    code f = [(a, w) | a <- [functionStart f, functionStart f + 4 .. functionEnd f - 4], not (isData a), Just w <- [E.wordAt elf a]]
    -- Direct targets and the transfers the walk cannot follow.
    transfers f = foldr step ([], []) (zip (Nothing : map Just instructions) instructions)
      where
        instructions = code f
        step (previous, (address, word)) (targets, unfollowed) = case W.classify W.Permissive address word of
          W.Call target -> (target : targets, unfollowed)
          W.Jump _ target | target < functionStart f || target >= functionEnd f -> (target : targets, unfollowed)
          W.RegisterCall register -> (targets, (address, "register call through " ++ A32.regName register) : unfollowed)
          W.RegisterJump _ register -> (targets, (address, "register jump through " ++ A32.regName register) : unfollowed)
          W.Refuse W.ComputedBranch -> (targets, (address, "computed branch") : unfollowed)
          W.Refuse W.LoadedBranch | not (localTable f previous address word) -> (targets, (address, "loaded branch") : unfollowed)
          W.Refuse W.ThumbCall -> (targets, (address, "BLX to Thumb") : unfollowed)
          _ -> (targets, unfollowed)
    -- A switch: `add rB, pc, #imm` then `ldr pc, [rB, rI, lsl #2]`, its table the data words at
    -- the `add`'s address, every entry inside the function.
    localTable f (Just (addAddress, add)) address load =
      load .&. 0x0ff0fff0 == 0x0790f100 && add .&. 0x0fff0000 == 0x028f0000 && addAddress + 4 == address
        && (add `shiftR` 12) .&. 0xf == (load `shiftR` 16) .&. 0xf
        && not (null slots) && all (\target -> target >= functionStart f && target < functionEnd f) slots
      where
        table = addAddress + 8 + ((add .&. 0xff) `rotateR` fromIntegral (2 * ((add `shiftR` 8) .&. 0xf)))
        slots = [slot | a <- takeWhile (\a -> a < functionEnd f && isData a) [table, table + 4 ..], Just slot <- [E.wordAt elf a]]
    localTable _ Nothing _ _ = False
    roots = [(entryLabel e, [functionName f | f <- functions, entryMatches e (functionName f)]) | e <- entries]
    missing = [label | (label, []) <- roots]
    rootFunctions = [f | (_, names) <- roots, name <- names, f <- functions, functionName f == name]
    -- Breadth-first from the roots; each visited function keeps the path that reached it.
    walk seen [] = seen
    walk seen ((f, path) : rest)
      | M.member (functionStart f) seen = walk seen rest
      | otherwise =
          let path' = path ++ [functionName f]
              (targets, _) = transfers f
              next = if isPanicSink (functionName f) then [] else [(callee, path') | t <- targets, Just callee <- [owner t]]
          in walk (M.insert (functionStart f) (f, path') seen) (rest ++ next)
    visited = walk M.empty [(f, []) | f <- rootFunctions]
    panics = [Reached (functionName f) path | (f, path) <- M.elems visited, isPanicSink (functionName f)]
    indirect = maybe [] (\address -> [("", address, "Thumb code")]) (E.thumbCode elf) ++
      [ (functionName f, address, why)
      | (f, _) <- M.elems visited, not (isPanicSink (functionName f)), (address, why) <- snd (transfers f) ]
    external = S.fromList [t | (f, _) <- M.elems visited, t <- fst (transfers f), isNothing (owner t)]

gateJson :: GateResult -> Value
gateJson result = object
  [ "passed" .= gatePassed result
  , "entries" .= [object ["entry" .= label, "symbols" .= names] | (label, names) <- gateRoots result]
  , "entries_not_linked" .= gateMissing result
  , "functions_reached" .= gateReached result
  , "panics" .= [object ["sink" .= reachedName r, "path" .= reachedPath r] | r <- gatePanics result]
  , "unfollowed_transfers" .= [object ["function" .= name, "address" .= hex address, "transfer" .= why] | (name, address, why) <- gateIndirect result]
  , "targets_outside_functions" .= map hex (gateExternal result)
  , "meaning" .= ("a static walk of direct calls and tail jumps from the trace's normal-operation entries; it fails when an entry reaches core::panicking, rust_begin_unwind or rb_unit_panic*, or when a reached function makes a transfer the walk cannot follow; panic_record and xm1_trace_panic (terminal) are not entries" :: String) ]
  where hex value = "0x" ++ replicate (8 - length (showHex value "")) '0' ++ showHex value ""
