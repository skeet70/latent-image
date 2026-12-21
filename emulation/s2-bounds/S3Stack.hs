{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of loader A's 24 S3a, S3b and S3c entries and the two K7a count routines on the K7a stock-role
-- twin, on K6 (stock services) and on K7a (K6 with the owned services), each walked by the stock walker. The count
-- routines are walked only where they are staged.
-- Arguments: image4, twin FFBOOT, K6 FFBOOT, K7a FFBOOT, carriers.json (code carriers {start, bytes}).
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
import Numeric (showHex)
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

-- | The walked entries: the own-first slots, the global-lock roots, then the vector's lock helpers.
entries :: [(String, Word32)]
entries =
  [ ("exception_loop", 0x441b4), ("exception_delivery", 0x44288)
  , ("slot_c", 0x44f2c), ("slot_8", 0x450f0), ("slot_10", 0x45270), ("slot_14", 0x453f0)
  , ("slot_20", 0x45b40), ("slot_24", 0x45cd4), ("slot_2c", 0x46004), ("slot_30", 0x46200), ("slot_34", 0x46398)
  , ("slot_40", 0x46a00), ("slot_44", 0x46c80), ("slot_48", 0x46e38), ("slot_50", 0x46fcc), ("slot_54", 0x471b0)
  , ("slot_58", 0x47354), ("slot_5c", 0x47428), ("slot_11c", 0x4c28c), ("slot_124", 0x4c36c), ("slot_118", 0x4c434)
  , ("slot_120", 0x4c530), ("slot_140", 0x4c9dc), ("slot_144", 0x4cac0) ]

-- | The K7a count routines, in K5's retired run.
countRoutines :: [(String, Word32)]
countRoutines = [("k7a_note", 0x44810), ("k7a_gate", 0x448f4)]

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
-- a popped entry its callback.
classify :: SS.StockCode -> Word32 -> A32.Reg -> Either String SiteKind
classify code site = go (24 :: Int) (site - 4)
  where
    go 0 _ _ = Left ("no defining load before " ++ hex site)
    go budget at register = do
      word <- maybe (Left ("no code at " ++ hex at)) Right (SS.codeWord code at)
      case A32.decode at word of
        A32.Load (A32.Cond 14) A32.Word False rt _ (A32.OffsetImmediate offset) A32.OffsetOnly | rt == register -> case offset of
          0xc -> Right Acquire
          0x10 -> Right Release
          0x8 -> Right Release
          0x4 -> Right Callback
          _ -> Left ("unclassified load before " ++ hex site)
        A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate from A32.LSL 0) | rd == register ->
          go (budget - 1) (at - 4) from
        _ | register `elem` writes at word -> Left ("unclassified definition before " ++ hex site)
          | otherwise -> go (budget - 1) (at - 4) register

main :: IO ()
main = do
  [image4Path, stockPath, k6Path, ownedPath, carriersPath] <- getArgs
  image4 <- B.readFile image4Path
  stock <- B.readFile stockPath
  k6 <- B.readFile k6Path
  owned <- B.readFile ownedPath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  unless (B.length image4 == 0x282800 && all ((== 0x171be40) . B.length) [stock, k6, owned]) (fail "unexpected image geometry")
  stockRole <- role "stock" stock carriers False
  k6Role <- role "k6" k6 carriers True
  ownedRole <- role "owned" owned carriers True
  L.putStr (J.encode (J.object ["stock" J..= stockRole, "k6" J..= k6Role, "owned" J..= ownedRole]) <> "\n")

role :: String -> B.ByteString -> [Span] -> Bool -> IO J.Value
role name image carriers ownedCode = do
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
      -- K7a's ranges hold owned code when its count routine's first word is a `push`.
      taskStaged = maybe False (\word -> word .&. 0xffff0000 == 0xe92d0000) (SS.codeWord code 0x44810)
      blxSites = [ (address, register) | range@(low, high) <- ownedRanges' ++ taskRanges, range `notElem` unstaged
                 , address <- [low, low + 4 .. high - 4]
                 , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
      targets kind = case (kind, lockMethods) of
        (Acquire, [acquire, _]) -> [acquire]
        (Release, [_, release]) -> [release]
        _ -> callbacks
  sites <- if ownedCode then either fail pure (mapM (\(site, register) -> (,) site <$> classify code site register) blxSites) else pure []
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
    , "count_routines" J..= [row label entry | taskStaged, (label, entry) <- countRoutines]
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
