{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of loader A's task create `+0x0` and delete `+0x4` on the K7c stock-role twin, on K7a (stock
-- task records) and on K7c (K7a with the owned records), each walked by the stock walker as S3Stack walks K7a.
-- Arguments: image4, twin FFBOOT, K7a FFBOOT, K7c FFBOOT, carriers.json (code carriers {start, bytes}).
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
entries = [("slot_0", 0x4d094), ("slot_4", 0x4d1a4)]

-- | The owned code ranges whose `blx` sites the owned roles declare: K1's timer extent, K2's to K5's banks and runs,
-- K7a's runs, then K7c's entry run and bank.
ownedRanges' :: [(Word32, Word32)]
ownedRanges' =
  [ (0x44a50, 0x44f2c), (0xb10c00, 0xb18000), (0x48edc, 0x4a9bc), (0x4d49c, 0x4d5bc), (0x4b41c, 0x4bd4c)
  , (0x4d6c4, 0x4d818), (0xb19000, 0xb1a000), (0x47604, 0x48044), (0x4d2a8, 0x4d39c)
  , (0xb1b000, 0xb1e000), (0x480cc, 0x48e38), (0x4d39c, 0x4d49c)
  , (0xb1f000, 0xb20000), (0x444e4, 0x44634), (0x44744, 0x44810)
  , (0x44810, 0x449c0), (0x44f2c, 0x454f0), (0x45b40, 0x45e54), (0x46004, 0x46534), (0x46a00, 0x46e48)
  , (0x46fcc, 0x47540), (0x4c28c, 0x4c620), (0x4c9dc, 0x4cbd8) ]

recordRanges :: [(Word32, Word32)]
recordRanges = [(0x4d094, 0x4d2a8), (0xb23000, 0xb24000)]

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

-- | As S3Stack classifies an owned `blx rM`.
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
      -- K7c's ranges hold owned code when create's entry is a branch.
      recordsStaged = maybe False (\word -> word .&. 0xff000000 == 0xea000000) (SS.codeWord code 0x4d094)
      blxSites = [ (address, register) | (low, high) <- ownedRanges' ++ [range | recordsStaged, range <- recordRanges]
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
  pure (J.object
    [ "role" J..= name
    , "records_staged" J..= recordsStaged
    , "entries" J..= [describe label entry (walk entry) | (label, entry) <- entries] ])

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

describe :: String -> Word32 -> Either SS.StackRefusal SS.StackReport -> J.Value
describe name entry (Left refusal) = J.object ["name" J..= name, "entry" J..= hex entry, "refusal" J..= show refusal]
describe name entry (Right report) = let SS.StackDepth bytes = SS.reportDepth report in J.object
  ["name" J..= name, "entry" J..= hex entry, "bytes" J..= bytes, "chain" J..= map hex (SS.reportChain report),
   "conditions" J..= map show (foldr (:) [] (SS.reportConditions report))]
