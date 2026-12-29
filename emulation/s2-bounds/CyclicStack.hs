{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of loader A's eight cyclic entries on the K8 stock-role twin, on K7a (stock cyclic entries)
-- and on K8 (K7a with the owned entries and their bank bodies), each walked by the stock walker, with the tick
-- callback through K1's tick and the IRQ preemption peak. The application handler that cyclic expiry calls is
-- declared with no target in every role, at stock 0x4bf08 and at the `blx` in K8's expire body whose register a
-- load at offset 8 (the creation record's handler word) defines.
-- Arguments: image4, twin FFBOOT, K7a FFBOOT, K8 FFBOOT, carriers.json (code carriers {start, bytes}).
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

entries :: [(String, Word32)]
entries =
  [ ("configure", 0x4be3c), ("schedule", 0x4be84), ("expire", 0x4beb0), ("initialize", 0x4bf3c)
  , ("slot_110_start", 0x4bfcc), ("slot_114_stop", 0x4c13c), ("slot_108_create", 0x4d818), ("slot_10c_delete", 0x4d8a8) ]

-- | The owned code ranges whose `blx` sites the owned roles declare: K1's timer extent, K2's to K5's banks and runs,
-- K7a's runs and K8's bank.
ownedRanges', taskRanges :: [(Word32, Word32)]
ownedRanges' =
  [ (0x44a50, 0x44f2c), (0xb10c00, 0xb18000), (0x48edc, 0x4a9bc), (0x4d49c, 0x4d5bc), (0x4b41c, 0x4bd4c)
  , (0x4d6c4, 0x4d818), (0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)
  , (0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)
  , (0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0) ]
taskRanges =
  [ (0x44810, 0x449c0), (0x44f2c, 0x454f0), (0x45b40, 0x45e54), (0x46004, 0x46534), (0x46a00, 0x46e48)
  , (0x46fcc, 0x47540), (0x4c28c, 0x4c620), (0x4c9dc, 0x4cbd8) ]

cyclicBank :: (Word32, Word32)
cyclicBank = (0xb24000, 0xb25000)

lineCallback :: (Word32, Word32)
lineCallback = (0x40b24, 0x40b38)

stockCallbackSite, cyclicHandlerSite, tickEntry, expireEntry :: Word32
stockCallbackSite = 0x44e58
cyclicHandlerSite = 0x4bf08
tickEntry = 0x44d8c
expireEntry = 0x4beb0

lockMethods, callbacks :: [Word32]
lockMethods = [0x439d8, 0x43a14]
callbacks = [0x44318, 0x44634, 0x4beb0]

data SiteKind = Acquire | Release | Callback | Handler deriving (Show)

-- | An owned `blx rM`'s kind from the load that last defined rM, following `mov` copies backward: offset 0xc from a
-- context is the acquire method, 0x10 from a context or 8 from a lock record the release method, 4 from a popped
-- entry its callback; inside `handlerBody`, offset 8 is the creation record's handler.
classify :: SS.StockCode -> (Word32, Word32) -> Word32 -> A32.Reg -> Either String SiteKind
classify code handlerBody site = go (24 :: Int) (site - 4)
  where
    go 0 _ _ = Left ("no defining load before " ++ hex site)
    go budget at register = do
      word <- maybe (Left ("no code at " ++ hex at)) Right (SS.codeWord code at)
      case A32.decode at word of
        A32.Load (A32.Cond 14) A32.Word False rt _ (A32.OffsetImmediate offset) A32.OffsetOnly | rt == register -> case offset of
          0xc -> Right Acquire
          0x10 -> Right Release
          0x8 | site >= fst handlerBody && site < snd handlerBody -> Right Handler
              | otherwise -> Right Release
          0x4 -> Right Callback
          _ -> Left ("unclassified load before " ++ hex site)
        A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate from A32.LSL 0) | rd == register ->
          go (budget - 1) (at - 4) from
        _ | register `elem` writes at word -> Left ("unclassified definition before " ++ hex site)
          | otherwise -> go (budget - 1) (at - 4) register

main :: IO ()
main = do
  [image4Path, twinPath, k7aPath, ownedPath, carriersPath] <- getArgs
  image4 <- B.readFile image4Path
  twin <- B.readFile twinPath
  k7a <- B.readFile k7aPath
  owned <- B.readFile ownedPath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  unless (B.length image4 == 0x282800 && all ((== 0x171be40) . B.length) [twin, k7a, owned]) (fail "unexpected image geometry")
  twinRole <- role "stock" twin carriers False
  k7aRole <- role "k7a" k7a carriers True
  ownedRole <- role "owned" owned carriers True
  L.putStr (J.encode (J.object ["stock" J..= twinRole, "k7a" J..= k7aRole, "owned" J..= ownedRole]) <> "\n")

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
      branchAt address = maybe False (\word -> word .&. 0xff000000 == 0xea000000) (SS.codeWord code address)
      branchTarget address = case SS.codeWord code address of
        Just word | word .&. 0xff000000 == 0xea000000 ->
          let offset = fromIntegral (word .&. 0xffffff) :: Int
              signed = if offset >= 0x800000 then offset - 0x1000000 else offset
           in fromIntegral (fromIntegral address + 8 + 4 * signed :: Int)
        _ -> 0
      -- K8's expire body runs from its entry branch's target to its first `pop {..., pc}`.
      cyclicStaged = branchAt expireEntry
      expireBody = let start = branchTarget expireEntry
                       pops = [a | a <- [start, start + 4 .. start + 0x200], Just w <- [SS.codeWord code a], w .&. 0xffff8000 == 0xe8bd8000]
                    in (start, case pops of { (a : _) -> a; [] -> start })
      unstaged = [range | not (branchAt 0x47604), range <- [(0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)]]
        ++ [range | not (branchAt 0x4813c), range <- [(0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)]]
        ++ [range | SS.codeWord code 0x44568 /= Just 0xe300c008, range <- [(0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x449c0)]]
        ++ [range | not taskStaged, range <- taskRanges]
        ++ [cyclicBank | not cyclicStaged]
      taskStaged = maybe False (\word -> word .&. 0xffff0000 == 0xe92d0000) (SS.codeWord code 0x44810)
      blxSites = [ (address, register) | range@(low, high) <- ownedRanges' ++ taskRanges ++ [cyclicBank], range `notElem` unstaged
                 , address <- [low, low + 4 .. high - 4]
                 , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
      targets kind = case (kind, lockMethods) of
        (Acquire, [acquire, _]) -> [acquire]
        (Release, [_, release]) -> [release]
        (Handler, _) -> []
        _ -> callbacks
  sites <- if ownedCode then either fail pure (mapM (\(site, register) -> (,) site <$> classify code expireBody site register) blxSites) else pure []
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
    , "cyclic_staged" J..= cyclicStaged
    , "declared_sites" J..= [J.object ["site" J..= hex site, "kind" J..= show kind] | (site, kind) <- sites]
    , "entries" J..= [row label entry | (label, entry) <- entries]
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
