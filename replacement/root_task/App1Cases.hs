-- | The numbered stops of the media route, the property service and the record store on staged bytes, and the two sender
-- controls' hooks. The route's parent must loop where the route stops with its unit and line.
module Main (main) where

import Control.Monad (forM)
import qualified Data.ByteString as B
import Data.List (isSuffixOf)
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.NativeObservation as N
import Emulation.OwnedCase
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import Replacement.RootTask.App1Controls (controlState)
import Replacement.RootTask.NandGuards (branchTarget, wordAt)
import Numeric (readHex)
import System.Environment (getArgs)
import System.FilePath ((</>))

data Ending
  = StopsWith Word32 Word32 Word32  -- ^ at this address, with this unit and line in r0 and r1
  | Spins Word32  -- ^ with this many bytes on the stack
  | Yields Word32  -- ^ at the `yield` the parent's panic handler repeats, with this many bytes on the stack
  | ReturnsWith [(Word32, Word32)]  -- ^ with the caller's r4 to r11 and sp, and these words

data Case = Case
  { name :: String
  , image :: B.ByteString
  , entry :: Word32
  , registers :: [Word32]
  , state :: [(Word32, Word32)]
  , ending :: Ending }

session, header, payload, sentinel, stackTop :: Word32
session = 0x91027c
header = 0x1700000
payload = 0x1700040
sentinel = 0x1f00000
stackTop = 0xa25400

stock :: [(Word32, [Word32])]
stock = [(at, [0xe3a00000, 0xe12fff1e]) | at <- [0x72503c, 0x7240c8, 0x723ce8]]  -- send, sleep, delay: mov r0, #0; bx lr

-- | An open of handle 0x77 by the primary class, with twenty other handles held in the first @held@ slots.
openState :: Word32 -> [(Word32, Word32)]
openState held =
  [(header, 0x65652c17), (header + 4, 4), (header + 8, payload), (payload, 0x71c634), (session + 8, 0x77), (session + 12, held)]
    ++ [(session + 20 + 4 * slot, 0x100 + slot) | slot <- [0 .. held - 1]]

stopCases :: B.ByteString -> B.ByteString -> [Case]
stopCases parent route = concat
  [ [Case (title ++ "-parent") parent at args words' parentEnding, Case (title ++ "-route") route at args words' (StopsWith stop 3 line)]
  | (title, at, args, words', parentEnding, stop, line) <-
      [ ("panic-handler", 0xae0064, [], [], Yields 8, 0xae006c, 7)
      , ("route-bounds-check", 0xae85b8, [], [], Yields 24, 0xae006c, 7)
      , ("full-handle-table", 0xae18f4, [header, 1, 2], openState 20, Spins 16, 0x721584, 237) ] ]
  ++ [Case ("one-free-slot-" ++ title) boot 0xae18f4 [header, 1, 2] (openState 19) (ReturnsWith [(session, 2), (session + 12, 20), (session + 20 + 76, 0x77)])
     | (title, boot) <- [("parent", parent), ("route", route)]]

-- | The stops of the property service and the record store, each reached from a caller in its own unit.
settingsCases :: (String -> Either String Word32) -> B.ByteString -> Either String [Case]
settingsCases address boot = do
  panics <- address "rust_begin_unwind"
  unwraps <- address "unwrap_failed"
  contract <- address "xm1_settings_contract_violation"
  pure
   [ Case "property-panic" boot unwraps [] [] (StopsWith (panics + 8) 0x1d 505)
   , Case "settings-contract" boot contract [] [] (StopsWith 0x62fbf8 0x1d 43)
   , Case "record-range-past-end" boot 0x6ad734 [payload, 16, 12, 8] [] (StopsWith 0x6ad698 0x1e 409)
   , Case "record-range-at-end" boot 0x6ad734 [payload, 16, 8, 8] [] (ReturnsWith []) ]

-- | The hooks of the two sender controls. The loader's request and receive functions are replaced by returns.
controlCases :: B.ByteString -> B.ByteString -> Either String [Case]
controlCases held two = do
  (_, heldReady, heldBorrowed) <- hooks held 0x68
  (request, twoReady, twoBorrowed) <- hooks two 0x100
  let task60 = 0xad2084
  pure
    [ Case "held-sender-arms" (stubbed held 0x38 0) 0x73ac94 [7, 0, 0] [(heldReady, 1)] (ReturnsWith [(controlState, 1), (heldBorrowed, 1)])
    , Case "held-sender-before-start" (stubbed held 0x38 0) 0x73ac94 [7, 0, 0] [] (ReturnsWith [(controlState, 0), (heldBorrowed, 0)])
    , Case "held-sender-third-sleep" held 0xad203c [1] [(controlState + 4, 2), (heldBorrowed, 1)] (ReturnsWith [(controlState + 4, 3), (heldBorrowed, 1)])
    , Case "held-sender-fourth-sleep" held 0xad203c [1] [(controlState + 4, 3), (heldBorrowed, 1)] (ReturnsWith [(controlState + 4, 4), (heldBorrowed, 0)])
    , Case "two-callers-holder-met" (stubbed two 0x80 0) 0x73ac94 [7, 0, 0] [(twoReady, 1), (controlState, 1), (controlState + 4, 1)]
        (ReturnsWith [(controlState, 2), (controlState + 4, 2), (controlState + 8, 7), (controlState + 12, 0), (twoBorrowed, 0)])
    , Case "two-callers-first-request" (stubbed two 0x80 0) 0x73ac94 [7, 0, 0] [(twoReady, 1)] (ReturnsWith [(controlState, 1), (twoBorrowed, 0)])
    , Case "two-callers-task60-meets" (stub (receiveOf two) [0xe12fff1e] (put request [0xe2800040, 0xe12fff1e] two)) task60 []
        [(controlState, 2), (controlState + 8, 7), (twoBorrowed, 1)] (ReturnsWith [(controlState + 4, 1), (controlState + 24, 0x47), (twoBorrowed, 1)])
    , Case "two-callers-task60-alone" (stub (receiveOf two) [0xe12fff1e] two) task60 [] [(controlState, 1)]
        (ReturnsWith [(controlState + 4, 0), (controlState + 16, 1), (controlState + 20, 0)]) ]
  where
    hooks boot literals = do
      request <- target boot (if literals == 0x68 then 0xad2038 else 0xad2080)
      pure (request, wordAt boot (0xad2000 + literals), wordAt boot (0xad2004 + literals))
    target boot pc = maybe (Left "a control's hook does not branch") Right (branchTarget pc (wordAt boot pc))
    stubbed boot resume value = either (const boot) (\at -> put at [0xe3a00000 + value, 0xe12fff1e] boot) (target boot (0xad2000 + resume))
    receiveOf boot = branchTarget 0xad2088 (wordAt boot 0xad2088)
    stub at body boot = maybe boot (\pc -> put pc body boot) at

-- | The one symbol of an @llvm-nm@ listing whose name ends so.
symbolEnding :: String -> String -> Either String Word32
symbolEnding listing suffix = case [address | row <- lines listing, name' : _ <- [reverse (words row)], suffix `isSuffixOf` name', (address, "") : _ <- [readHex (takeWhile (/= ' ') row)]] of
  [address] -> Right address
  _ -> Left ("no single symbol ends in " ++ suffix)

put :: Word32 -> [Word32] -> B.ByteString -> B.ByteString
put at body boot = B.concat [B.take start boot, new, B.drop (start + B.length new) boot]
  where
    start = fromIntegral at
    new = B.concat (map U.putWord32 body)

-- | Stock's routing body and services, the request entry, the loader, the controls' hooks and the file service.
code :: [(Word32, Word32)]
code = [(0x62c000, 0x630000), (0x6ad000, 0x6ae000), (0x721108, 0x721848), (0x723c00, 0x724200), (0x725000, 0x725100), (0x73ac00, 0x73acc0), (0xacaa00, 0xacf700), (0xad2000, 0xad2200), (0xae0000, 0xaea000)]

-- | The session, the loader's BSS, the controls' state words and the message.
memory :: [(Word32, Word32)]
memory = [(0x910200, 0x910300), (0xacfa00, 0xacfd00), (0xad2200, 0xad2240), (header, header + 0x100)]

spec :: Case -> CaseSpec
spec c = CaseSpec
  { caseId = name c
  , caseProvenance = "Words of a staged FFBOOT, with the services and loader functions the case names replaced by returns"
  , caseExclusion = "The kernel's send, sleep and delay return 0 at once."
  , caseEntry = address (entry c)
  , caseExit = address sentinel
  , caseRegions = [region ("code-" ++ show low) low ReadExecute (bytesOf low high) | (low, high) <- code]
      ++ [region ("data-" ++ show low) low ReadWrite (bytesOf low high) | (low, high) <- memory]
      ++ [region "return" sentinel ReadExecute (U.putWord32 0xe12fff1e), region "stack" (stackTop - 0x400) ReadWrite (B.replicate 0x400 0)]
  , caseFunctions = [(address low, high - low) | (from, to) <- code, (low, high) <- if from < entry c && entry c < to then [(from, entry c), (entry c, to)] else [(from, to)]]
  , caseInitial = zip [N.R0 .. N.R12] (registers c ++ drop (length (registers c)) [0x12340000 ..]) ++ [(N.Sp, stackTop), (N.Lr, sentinel), (N.Cpsr, 0x60000013)]
  , caseExpectedStatus = case ending c of StopsWith {} -> N.StopAddress; Yields _ -> N.StopAddress; Spins _ -> N.InstructionBudget; ReturnsWith _ -> N.Returned
  , caseExpectedRegisters = [case ending c of StopsWith at _ _ -> (N.Pc, at); Yields held -> (N.Sp, stackTop - held); Spins held -> (N.Sp, stackTop - held); ReturnsWith _ -> (N.Sp, stackTop)]
  , caseExpectedMemory = []
  , caseIgnoredMemory = []
  , caseCp14Identity = Nothing
  , caseKernel = Just (KernelCase (InstructionLimit 20000) (case ending c of StopsWith at _ _ -> Just (address at); Yields _ -> Just (address 0xae006c); _ -> Nothing) Nothing Nothing Nothing [] [] Nothing Nothing)
  }
  where
    address = N.GuestAddress . fromIntegral
    region title low permission bytes = mkRegion (N.RegionId title) (address low) (B.length bytes) permission bytes
    boot = M.foldrWithKey (\at word -> put at [word]) (image c) (M.fromList (state c ++ [(at + 4 * n, word) | (at, body) <- stock, (n, word) <- zip [0 ..] body]))
    bytesOf low high = B.take (fromIntegral (high - low)) (B.drop (fromIntegral low) boot)

holds :: Case -> N.NativeObservation -> Bool
holds c outcome = case ending c of
  StopsWith at unit line -> N.nativeStatus outcome == N.StopAddress && register N.Pc at && register N.R0 unit && register N.R1 line && wordAt (image c) at == 0xef57544e
  Spins held -> N.nativeStatus outcome == N.InstructionBudget && register N.Sp (stackTop - held)
  Yields held -> N.nativeStatus outcome == N.StopAddress && register N.Sp (stackTop - held) && wordAt (image c) 0xae006c == 0xe320f001
  ReturnsWith words' -> N.nativeStatus outcome == N.Returned && register N.Sp stackTop
    && and [register r value | (r, value) <- zip [N.R4 .. N.R11] [0x12340000 + 4 ..]]
    && and [wordOf at == Just value | (at, value) <- words']
  where
    register r value = N.lookupRegister r outcome == Just value
    wordOf at = case [(low, bytes) | (low, high) <- memory, low <= at, at < high, Just bytes <- [lookup (N.RegionId ("data-" ++ show low)) (N.nativeMemory outcome)]] of
      (low, bytes) : _ -> Just (readWordAt bytes (fromIntegral (at - low)))
      [] -> Nothing

main :: IO ()
main = getArgs >>= \args -> case args of
  [runner, parentBoot, routeBoot, heldBoot, twoBoot, settingsBoot, settingsSymbols, directory] -> do
    [parent, route, held, two, settings] <- mapM (H.readRegular 0x2000000) [parentBoot, routeBoot, heldBoot, twoBoot, settingsBoot]
    controls <- either H.failH pure (controlCases held two)
    listing <- readFile settingsSymbols
    stops <- either H.failH pure (settingsCases (symbolEnding listing) settings)
    let cases = stopCases parent route ++ controls ++ stops
    observed <- writeBatch (directory </> "cases") (map spec cases) >>= loadObservedBatch runner
    verdicts <- forM (zip cases observed) $ \(c, (_, outcome)) -> do
      putStrLn (name c ++ ": " ++ show (N.nativeStatus outcome) ++ (if holds c outcome then "" else "  FAIL " ++ show (N.lookupRegister N.Pc outcome, N.lookupRegister N.R0 outcome, N.lookupRegister N.R1 outcome)))
      pure (holds c outcome)
    H.ensure (and verdicts) "a stop or control case differs"
    putStrLn ("APP1 cases: " ++ show (length verdicts) ++ " pass")
  _ -> H.failH "usage: app1-cases RUNNER PARENT_FFBOOT ROUTE_FFBOOT HELD_SENDER_FFBOOT TWO_CALLERS_FFBOOT SETTINGS_FFBOOT SETTINGS_SYMBOLS SCRATCH_DIR"
