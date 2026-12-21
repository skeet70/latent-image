{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of loader A's eight K7b entries (the S3d services and the timeout and delay callbacks), K5's
-- release and forced release, the K7b count routine and the tick callback path on the K7b stock-role twin, on K7a
-- (stock S3d) and on K7b, each walked by the stock walker.
-- Arguments: image4, twin FFBOOT, K7a FFBOOT, K7b FFBOOT, carriers.json (code carriers {start, bytes}), and the K7b
-- count routine's address in hex, or `-` when the counts are inline.
module Main (main) where

import Control.Monad (unless)
import qualified A32
import qualified Data.Aeson as J
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import qualified Emulation.InterfaceInitializer as I
import qualified Emulation.LoaderPrefixWitness as P
import qualified Emulation.PrimaryInitializerSource as PS
import Numeric (readHex, showHex)
import Replacement.StartupArtifact.StackBounds
import Replacement.StartupArtifact.Types (Guest (..), Span (..), Target (Image4))
import StackWalk (writes)
import qualified StockStack as SS
import System.Environment (getArgs)

data Carrier = Carrier Span

instance J.FromJSON Carrier where
  parseJSON = J.withObject "code carrier" $ \row -> do
    start <- row J..: "start"
    bytes <- row J..: "bytes"
    pure (Carrier (Span Image4 (Guest start) (Guest (start + bytes))))

-- | The walked entries: the S3d slots, the two tick callbacks, then K5's release and forced release.
entries :: [(String, Word32)]
entries =
  [ ("slot_18", 0x454f0), ("slot_1c", 0x4582c), ("slot_28", 0x45e54), ("slot_38", 0x46534), ("slot_3c", 0x467b4)
  , ("slot_4c", 0x46e48), ("timeout_callback", 0x44318), ("delay_callback", 0x44634)
  , ("helper_release", 0x44568), ("helper_forced", 0x44744) ]

-- | K7b's ranges: its in-place runs and its bank.
lifecycleRanges :: [(Word32, Word32)]
lifecycleRanges =
  [ (0x44318, 0x444e4), (0x44634, 0x44744), (0x449c0, 0x44a50), (0x454f0, 0x45b40), (0x45e54, 0x46004)
  , (0x46534, 0x46a00), (0x46e48, 0x46fcc), (0xb21000, 0xb23000) ]

-- | The K7a runs whose `blx` sites the K7a role declares: the count routines and the in-place services less the
-- exception loop and delivery, whose task-exception routine call has no declared target.
taskRanges :: [(Word32, Word32)]
taskRanges =
  [ (0x44810, 0x449c0), (0x44f2c, 0x454f0), (0x45b40, 0x45e54), (0x46004, 0x46534), (0x46a00, 0x46e48)
  , (0x46fcc, 0x47540), (0x4c28c, 0x4c620), (0x4c9dc, 0x4cbd8) ]

-- | The owned code ranges whose `blx` sites the owned roles declare (K1's timer extent, then K2's, K3's, K4's and
-- K5's banks and runs), the line-32 callback with its published-slot call, the stock tick's callback site, the lock
-- methods owner contexts install, the three tick callbacks and K1's tick entry.
ownedRanges' :: [(Word32, Word32)]
ownedRanges' =
  [ (0x44a50, 0x44f2c), (0xb10c00, 0xb18000), (0x48edc, 0x4a9bc), (0x4d49c, 0x4d5bc), (0x4b41c, 0x4bd4c)
  , (0x4d6c4, 0x4d818), (0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)
  , (0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)
  , (0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0) ]

lineCallback :: (Word32, Word32)
lineCallback = (0x40b24, 0x40b38)

stockCallbackSite, cyclicHandlerSite, tickEntry :: Word32
stockCallbackSite = 0x44e58
cyclicHandlerSite = 0x4bf08
tickEntry = 0x44d8c

lockMethods, callbacks :: [Word32]
lockMethods = [0x439d8, 0x43a14]
callbacks = [0x44318, 0x44634, 0x4beb0]

data SiteKind = Acquire | Release | Callback deriving (Show)

-- | An owned `blx rM`'s kind from the load that last defined rM, following `mov` copies backward: offset 0xc
-- from a context is the acquire method, 0x10 from a context or 8 from a lock record the release method, 4 from
-- a popped entry its callback. In K7b's ranges (`lifecycle`), which call no timer callback, offset 4 is a lock
-- record's acquire method, and a load at offset 0 takes its offset from the `add`/`orr` immediate that defined its
-- base.
classify :: Bool -> SS.StockCode -> Word32 -> A32.Reg -> Either String SiteKind
classify lifecycle code site = go (24 :: Int) (site - 4)
  where
    go 0 _ _ = Left ("no defining load before " ++ hex site)
    go budget at register = do
      word <- maybe (Left ("no code at " ++ hex at)) Right (SS.codeWord code at)
      case A32.decode at word of
        A32.Load (A32.Cond 14) A32.Word False rt base (A32.OffsetImmediate offset) A32.OffsetOnly | rt == register -> do
          effective <- if lifecycle && offset == 0 then baseOffset (64 :: Int) (at - 4) base else Right (fromIntegral offset)
          case effective of
            0xc -> Right Acquire
            0x10 -> Right Release
            0x8 -> Right Release
            0x4 | lifecycle -> Right Acquire
                | otherwise -> Right Callback
            _ -> Left ("unclassified load before " ++ hex site)
        A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate from A32.LSL 0) | rd == register ->
          go (budget - 1) (at - 4) from
        _ | register `elem` writes at word -> Left ("unclassified definition before " ++ hex site)
          | otherwise -> go (budget - 1) (at - 4) register
    baseOffset :: Int -> Word32 -> A32.Reg -> Either String Word32
    baseOffset 0 _ _ = Left ("no base definition before " ++ hex site)
    baseOffset budget at register = do
      word <- maybe (Left ("no code at " ++ hex at)) Right (SS.codeWord code at)
      case A32.decode at word of
        A32.DataProcessing (A32.Cond 14) op False rd _ (A32.Immediate value) | rd == register, op `elem` [A32.ADD, A32.ORR] -> Right value
        -- An epilogue's pop ends another path; the scanned block is reached by a branch past it.
        A32.LoadMultiple (A32.Cond 14) base _ True _ | base == A32.sp -> baseOffset (budget - 1) (at - 4) register
        _ | register `elem` writes at word -> Left ("unclassified base definition before " ++ hex site)
          | otherwise -> baseOffset (budget - 1) (at - 4) register

main :: IO ()
main = do
  [image4Path, stockPath, k7aPath, ownedPath, carriersPath, noteHex] <- getArgs
  notes <- case (noteHex, readHex noteHex) of
    ("-", _) -> pure []
    (_, [(address, "")]) -> pure [("k7b_note", address)]
    _ -> fail "the count routine address is hex or -"
  image4 <- B.readFile image4Path
  stock <- B.readFile stockPath
  k7a <- B.readFile k7aPath
  owned <- B.readFile ownedPath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  unless (B.length image4 == 0x282800 && all ((== 0x171be40) . B.length) [stock, k7a, owned]) (fail "unexpected image geometry")
  stockRole <- role [] "stock" stock carriers False
  k7aRole <- role [] "k7a" k7a carriers True
  ownedRole <- role notes "owned" owned carriers True
  L.putStr (J.encode (J.object ["stock" J..= stockRole, "k7a" J..= k7aRole, "owned" J..= ownedRole]) <> "\n")

role :: [(String, Word32)] -> String -> B.ByteString -> [Span] -> Bool -> IO J.Value
role countRoutines name image carriers ownedCode = do
  let extentOf base bytes = B.take bytes (B.drop base image)
      loaded base bytes = Segment (fromIntegral base) (extentOf base bytes)
      segments = [loaded 0x40000 0x20000, loaded 0xd0000 0x20000, loaded 0x61c000 0x400,
                  loaded 0x61c400 0x282800, loaded 0xaca400 0x127600, loaded 0xbf1a00 0x4f1e60, loaded 0x1100000 0x360000]
      cleared = [(0x89ec00,0xaca400), (0x1460000,0x171be40)]
      code = stockCodeOf segments carriers
      wordAt address = maybe (fail ("no code at " ++ hex address)) pure (SS.codeWord code address)
  rootA <- wordAt 0x40010
  rootB <- wordAt 0xd0010
  (storesA, _) <- either (fail . show) pure (PS.publications (extentOf 0x40000 0xdae0))
  storesB <- either (fail . show) pure (I.originalStores (extentOf 0xd0000 0xdaa0))
  let slots = rootSlotTargets rootA [(address,value) | PS.Publication (PS.Guest address) value _ <- storesA]
                rootB [(address,value) | I.ExpectedStore (P.Guest address) value <- storesB]
      -- K3's and K4's ranges hold owned code when A's semaphore signal and flag set entries, respectively, are
      -- branches; K5's when the release entry is its stub's first word, `movw r12, #8`.
      branchAt address = maybe False (\word -> word .&. 0xff000000 == 0xea000000) (SS.codeWord code address)
      unstaged = [range | not (branchAt 0x47604), range <- [(0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)]]
        ++ [range | not (branchAt 0x4813c), range <- [(0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)]]
        ++ [range | SS.codeWord code 0x44568 /= Just 0xe300c008, range <- [(0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0)]]
        ++ [range | not taskStaged, range <- taskRanges]
        ++ [range | not lifecycleStaged, range <- lifecycleRanges]
      -- K7a's ranges hold owned code when its count routine's first word is a `push`; K7b's when the timeout callback
      -- entry is a branch.
      taskStaged = maybe False (\word -> word .&. 0xffff0000 == 0xe92d0000) (SS.codeWord code 0x44810)
      lifecycleStaged = branchAt 0x44318
      blxSites = [ (address, register, range `elem` lifecycleRanges)
                 | range@(low, high) <- ownedRanges' ++ taskRanges ++ lifecycleRanges, range `notElem` unstaged
                 , address <- [low, low + 4 .. high - 4]
                 , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
      targets kind = case (kind, lockMethods) of
        (Acquire, [acquire, _]) -> [acquire]
        (Release, [_, release]) -> [release]
        _ -> callbacks
  sites <- if ownedCode then either fail pure (mapM (\(site, register, lifecycle) -> (,) site <$> classify lifecycle code site register) blxSites) else pure []
  let declared = M.fromList
        ( [(snd lineCallback, SS.CallbackSite [tickEntry] SS.DeclaredTargetsClosed), (cyclicHandlerSite, SS.CallbackSite [] SS.DeclaredTargetsClosed)]
          ++ (if ownedCode then [(site, SS.CallbackSite (targets kind) SS.DeclaredTargetsClosed) | (site, kind) <- sites]
              else [(stockCallbackSite, SS.CallbackSite callbacks SS.DeclaredTargetsClosed)]) )
  indirect <- either fail pure (indirectTargetsOf segments carriers cleared slots declared)
  let returning = indirect {SS.excludeFatalReports = True}
      walk entry = SS.stockDepth code (SS.Supplied M.empty) returning switchModel entry
      row label entry = describe label entry (walk entry)
  pure (J.object
    [ "role" J..= name
    , "declared_sites" J..= [J.object ["site" J..= hex site, "kind" J..= show kind] | (site, kind) <- sites]
    , "entries" J..= [row label entry | (label, entry) <- entries]
    , "count_routines" J..= [row label entry | lifecycleStaged, (label, entry) <- countRoutines]
    , "tick_callback" J..= row "line32_callback" (fst lineCallback)
    , "irq_preemption" J..= either (\reason -> J.object ["refusal" J..= reason]) (\bytes -> J.object ["bytes" J..= bytes])
        (irqPreemptionPeak code indirect 0x40000) ])

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

describe :: String -> Word32 -> Either SS.StackRefusal SS.StackReport -> J.Value
describe name entry (Left refusal) = J.object ["name" J..= name, "entry" J..= hex entry, "refusal" J..= show refusal]
describe name entry (Right report) = let SS.StackDepth bytes = SS.reportDepth report in J.object
  ["name" J..= name, "entry" J..= hex entry, "bytes" J..= bytes, "chain" J..= map hex (SS.reportChain report),
   "conditions" J..= map show (foldr (:) [] (SS.reportConditions report))]
