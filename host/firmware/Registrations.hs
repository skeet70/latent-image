-- | Callback registration lists of owned units and their composition check: every function an owned unit hands to
-- stock or to an owned kernel service, against the registrations FujiMod's scanout-pair observer records
-- (`XM1_SCANOUT_REGISTRATIONS`, `registrations.json`).
module Registrations
  ( Kind (..)
  , Api (..)
  , Context (..)
  , Owner (..)
  , Target (..)
  , Listed (..)
  , Observed (..)
  , Registration (..)
  , Ranges
  , Symbols
  , Difference (..)
  , apiName
  , parseApi
  , kindOf
  , parseList
  , parseRanges
  , parseSymbols
  , ownerAt
  , resolve
  , observedRegistrations
  , differences
  ) where

import Data.Char (isSpace)
import Data.List (find)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Numeric (readHex)

data Kind = CyclicHandler | KernelCyclic | TimerEntry | IrqHandler | ScanoutCallback | TaskEntry | SoftwareTimer
  | MessageCallback | ErrorCallback | MessageTrace
  deriving (Eq, Ord, Show, Enum, Bounded)

-- | The registration entry points the observer hooks.
data Api = DispatchRegisterCallback | CyclicCreateA | CyclicCreateB | IrqDefineA | IrqDefineB | TimerInsertA
  | TimerInsertB | ScanoutRegister | TaskCreateA | TaskCreateB | DispatchCreateTask | InterruptRegister
  | SoftwareTimerStart | ErrorCallbackSet | MessageTraceSet | SendMessage | FrameQueue
  deriving (Eq, Ord, Show, Enum, Bounded)

apiName :: Api -> String
apiName api = case api of
  DispatchRegisterCallback -> "dispatch-register-callback"
  CyclicCreateA -> "cyclic-create-a"
  CyclicCreateB -> "cyclic-create-b"
  IrqDefineA -> "irq-define-a"
  IrqDefineB -> "irq-define-b"
  TimerInsertA -> "timer-insert-a"
  TimerInsertB -> "timer-insert-b"
  ScanoutRegister -> "scanout-register"
  TaskCreateA -> "task-create-a"
  TaskCreateB -> "task-create-b"
  DispatchCreateTask -> "dispatch-create-task"
  InterruptRegister -> "interrupt-register"
  SoftwareTimerStart -> "software-timer-start"
  ErrorCallbackSet -> "error-callback"
  MessageTraceSet -> "message-trace"
  SendMessage -> "send-message"
  FrameQueue -> "frame-queue"

parseApi :: String -> Maybe Api
parseApi text = find ((== text) . apiName) [minBound .. maxBound]

kindOf :: Api -> Kind
kindOf api = case api of
  DispatchRegisterCallback -> CyclicHandler
  CyclicCreateA -> KernelCyclic
  CyclicCreateB -> KernelCyclic
  IrqDefineA -> IrqHandler
  IrqDefineB -> IrqHandler
  InterruptRegister -> IrqHandler
  TimerInsertA -> TimerEntry
  TimerInsertB -> TimerEntry
  ScanoutRegister -> ScanoutCallback
  FrameQueue -> ScanoutCallback
  TaskCreateA -> TaskEntry
  TaskCreateB -> TaskEntry
  DispatchCreateTask -> TaskEntry
  SoftwareTimerStart -> SoftwareTimer
  SendMessage -> MessageCallback
  ErrorCallbackSet -> ErrorCallback
  MessageTraceSet -> MessageTrace

kindName :: Kind -> String
kindName kind = case kind of
  CyclicHandler -> "cyclic-handler"
  KernelCyclic -> "kernel-cyclic"
  TimerEntry -> "timer-entry"
  IrqHandler -> "irq-handler"
  ScanoutCallback -> "scanout-callback"
  TaskEntry -> "task-entry"
  SoftwareTimer -> "software-timer"
  MessageCallback -> "message-callback"
  ErrorCallback -> "error-callback"
  MessageTrace -> "message-trace"

-- | Where the registered function runs: the line-32 tick with I clear (an application cyclic handler) or set (a
-- timer-entry callback), an interrupt line's handler, the scanout timing interrupt's dispatch, or a task.
data Context = TickOpen | TickMasked | Interrupt | ScanoutInterrupt | TaskContext
  deriving (Eq, Ord, Show)

parseContext :: String -> Maybe Context
parseContext text = lookup text
  [("tick-open", TickOpen), ("tick-masked", TickMasked), ("interrupt", Interrupt), ("scanout-interrupt", ScanoutInterrupt), ("task", TaskContext)]

data Owner = Unit String | Stock
  deriving (Eq, Ord, Show)

data Target = Symbol (Maybe String) String | Address Word32
  deriving (Eq, Show)

data Listed = Listed { listedUnit :: String, listedApi :: Api, listedTarget :: Target, listedRegistrant :: Owner
                     , listedContext :: Context }
  deriving (Eq, Show)

-- | `observedRegistrant` is the caller's return address.
data Observed = Observed { observedApi :: Api, observedTarget :: Maybe Word32, observedRegistrant :: Word32, observedCount :: Integer }
  deriving (Eq, Show)

data Registration = Registration { registrationApi :: Api, registrationTarget :: Word32, registrationOwner :: Owner }
  deriving (Eq, Ord, Show)

-- | Owned extents [start, end) by unit, from "UNIT[:SECTION] START END" lines.
type Ranges = [(String, Word32, Word32)]

-- | Owned function entries by name, from "ADDRESS UNIT NAME" lines.
type Symbols = M.Map String [(String, Word32)]

data Difference = Unobserved Registration [String] | Unlisted Registration Integer
  deriving (Eq, Show)

hex :: String -> Either String Word32
hex text = case readHex (dropPrefix text) of
  [(n, "")] | n <= 0xffffffff -> Right (fromInteger n)
  _ -> Left ("bad hex " ++ text)
  where dropPrefix ('0' : 'x' : rest) = rest
        dropPrefix rest = rest

-- | "KIND API TARGET REGISTRANT CONTEXT" rows of UNIT's list; `#` starts a comment. TARGET is NAME, UNIT:NAME or a
-- hex address; REGISTRANT is `self`, `stock` or a unit name. KIND must be the API's kind.
parseList :: String -> String -> Either String [Listed]
parseList unit text = mapM row (filter (not . null) (map (words . takeWhile (/= '#')) (lines text)))
  where
    row [kind, api, target, registrant, context] = do
      api' <- maybe (Left ("unknown API " ++ api)) Right (parseApi api)
      if kindName (kindOf api') == kind then Right () else Left (unit ++ ": " ++ api ++ " registers a " ++ kindName (kindOf api') ++ ", not a " ++ kind)
      context' <- maybe (Left ("unknown context " ++ context)) Right (parseContext context)
      let owner = case registrant of
            "self" -> Unit unit
            "stock" -> Stock
            other -> Unit other
          target' = case target of
            '0' : 'x' : _ -> Address <$> hex target
            _ -> Right (case break (== ':') target of
              (scope, ':' : name) -> Symbol (Just scope) name
              _ -> Symbol Nothing target)
      (\t -> Listed unit api' t owner context') <$> target'
    row other = Left (unit ++ ": bad registration row " ++ unwords other)

parseRanges :: String -> Either String Ranges
parseRanges text = mapM row [ws | ws@(name : _) <- map words (lines text), name /= "gate"]
  where
    row [name, start, end] = (,,) (takeWhile (/= ':') name) <$> hex start <*> hex end
    row other = Left ("bad range row " ++ unwords other)

parseSymbols :: String -> Either String Symbols
parseSymbols text = M.fromListWith (++) <$> mapM row (filter (not . all isSpace) (lines text))
  where
    row line = case words line of
      [address, unit, name] -> (\a -> (name, [(unit, a)])) <$> hex address
      _ -> Left ("bad symbol row " ++ line)

ownerAt :: Ranges -> Word32 -> Owner
ownerAt ranges address = maybe Stock (\(unit, _, _) -> Unit unit) (find (\(_, start, end) -> start <= address && address < end) ranges)

resolve :: Symbols -> Listed -> Either String Registration
resolve symbols row = (\target -> Registration (listedApi row) target (listedRegistrant row)) <$> case listedTarget row of
  Address address -> Right address
  Symbol scope name -> case [address | (unit, address) <- M.findWithDefault [] name symbols, maybe True (== unit) scope] of
    [address] -> Right address
    [] -> Left (listedUnit row ++ ": no owned symbol " ++ name)
    _ -> Left (listedUnit row ++ ": " ++ name ++ " names several owned functions; qualify it as UNIT:" ++ name)

-- | Observed registrations whose function lies in an owned extent, with their call counts.
observedRegistrations :: Ranges -> [Observed] -> M.Map Registration Integer
observedRegistrations ranges rows = M.fromListWith (+)
  [ (Registration (observedApi row) target (ownerAt ranges (observedRegistrant row)), observedCount row)
  | row <- rows, Just target <- [observedTarget row], ownerAt ranges target /= Stock ]

-- | Listed registrations no route made, with the units listing them, then observed registrations no list holds.
differences :: [(Registration, String)] -> M.Map Registration Integer -> [Difference]
differences listed observed =
  [Unobserved registration units | (registration, units) <- M.toList listedBy, not (M.member registration observed)]
    ++ [Unlisted registration count | (registration, count) <- M.toList observed, not (M.member registration listedBy)]
  where listedBy = M.fromListWith (++) [(registration, [unit]) | (registration, unit) <- listed]
