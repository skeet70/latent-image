{-# LANGUAGE OverloadedStrings #-}
-- | Static stack depths of the timer entries, the line-32 tick callback and the IRQ preemption peak on the
-- K1 stock-role twin (stock timer) and the K1 image (owned timer), both walked by the stock walker.
-- Arguments: image4, twin FFBOOT, owned FFBOOT, carriers.json (code carriers {start, bytes}).
module Main (main) where

import Control.Monad (unless)
import qualified A32
import qualified Data.Aeson as J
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

-- | One domain's timer extent, entries, line-32 callback with its published-slot call, the stock tick's
-- callback site, the lock methods owner contexts install, and the three tick callbacks.
data Domain = Domain
  { domainName :: String, extent :: (Word32, Word32), entries :: [(String, Word32)], lineCallback :: (Word32, Word32)
  , stockCallbackSite :: Word32, lockMethods :: [Word32], callbacks :: [Word32], cyclicHandlerSite :: Word32, loaderBase :: Word32 }

domains :: [Domain]
domains =
  [ Domain "a" (0x44a50, 0x44f2c) [("initialize", 0x44a50), ("insert", 0x44c60), ("remove", 0x44ca8), ("tick", 0x44d8c)]
      (0x40b24, 0x40b38) 0x44e58 [0x439d8, 0x43a14] [0x44318, 0x44634, 0x4beb0] 0x4bf08 0x40000
  , Domain "b" (0xd4a10, 0xd4eec) [("initialize", 0xd4a10), ("insert", 0xd4c20), ("remove", 0xd4c68), ("tick", 0xd4d4c)]
      (0xd0b24, 0xd0b38) 0xd4e18 [0xd398c, 0xd39c8] [0xd42d8, 0xd45f4, 0xdbe70] 0xdbec8 0xd0000 ]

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
  [image4Path, stockPath, ownedPath, carriersPath] <- getArgs
  image4 <- B.readFile image4Path
  stock <- B.readFile stockPath
  owned <- B.readFile ownedPath
  carriers <- J.eitherDecodeFileStrict' carriersPath >>= either fail (pure . map (\(Carrier s) -> s))
  unless (B.length image4 == 0x282800 && B.length stock == 0x171be40 && B.length owned == 0x171be40) (fail "unexpected image geometry")
  stockRole <- role "stock" stock carriers False
  ownedRole <- role "owned" owned carriers True
  L.putStr (J.encode (J.object ["cyclic_handler" J..= ("the application handler cyclic_expire calls (A 0x4bf08, B 0xdbec8) is declared with no target in both roles" :: String)
    , "stock" J..= stockRole, "owned" J..= ownedRole]) <> "\n")

role :: String -> B.ByteString -> [Span] -> Bool -> IO J.Value
role name image carriers ownedTimer = do
  let extentOf base bytes = B.take bytes (B.drop base image)
      loaded base bytes = Segment (fromIntegral base) (extentOf base bytes)
      segments = [loaded 0x40000 0x20000, loaded 0xd0000 0x20000, loaded 0x61c000 0x400,
                  loaded 0x61c400 0x282800, loaded 0xbf1a00 0x4f1e60, loaded 0x1100000 0x360000]
      cleared = [(0x89ec00,0xaca400), (0x1460000,0x171be40)]
      code = stockCodeOf segments carriers
      wordAt address = maybe (fail ("no code at " ++ hex address)) pure (SS.codeWord code address)
  rootA <- wordAt 0x40010
  rootB <- wordAt 0xd0010
  (storesA, _) <- either (fail . show) pure (PS.publications (extentOf 0x40000 0xdae0))
  storesB <- either (fail . show) pure (I.originalStores (extentOf 0xd0000 0xdaa0))
  let slots = rootSlotTargets rootA [(address,value) | PS.Publication (PS.Guest address) value _ <- storesA]
                rootB [(address,value) | I.ExpectedStore (P.Guest address) value <- storesB]
      blxSites domain = [ (address, register) | address <- [fst (extent domain), fst (extent domain) + 4 .. snd (extent domain) - 4]
                        , Just word <- [SS.codeWord code address], A32.BranchExchange (A32.Cond 14) True register <- [A32.decode address word] ]
      targets domain kind = case (kind, lockMethods domain) of
        (Acquire, [acquire, _]) -> [acquire]
        (Release, [_, release]) -> [release]
        _ -> callbacks domain
  ownedSites <- if ownedTimer
    then either fail pure (mapM (\domain -> mapM (\(site, register) -> (,) site <$> classify code site register) (blxSites domain)) domains)
    else pure (map (const []) domains)
  let declared = M.fromList (concat
        [ [(snd (lineCallback domain), SS.CallbackSite [snd (entryOf "tick" domain)] SS.DeclaredTargetsClosed)
          , (cyclicHandlerSite domain, SS.CallbackSite [] SS.DeclaredTargetsClosed)]
          ++ (if ownedTimer
                then [(site, SS.CallbackSite (targets domain kind) SS.DeclaredTargetsClosed) | (site, kind) <- sites]
                else [(stockCallbackSite domain, SS.CallbackSite (callbacks domain) SS.DeclaredTargetsClosed)])
        | (domain, sites) <- zip domains ownedSites ])
  indirect <- either fail pure (indirectTargetsOf segments carriers cleared slots declared)
  let returning = indirect {SS.excludeFatalReports = True}
      walk entry = SS.stockDepth code (SS.Supplied M.empty) returning switchModel entry
      row label entry = describe label entry (walk entry)
      peak domain = either (\reason -> J.object ["refusal" J..= reason]) (\bytes -> J.object ["bytes" J..= bytes])
        (irqPreemptionPeak code indirect (loaderBase domain))
  pure (J.object
    [ "role" J..= name
    , "domains" J..= [ J.object
        [ "domain" J..= domainName domain
        , "declared_sites" J..= (if ownedTimer then [J.object ["site" J..= hex site, "kind" J..= show kind] | (site, kind) <- sites]
                                  else [J.object ["site" J..= hex (stockCallbackSite domain), "kind" J..= ("Callback" :: String)]])
        , "entries" J..= [row label entry | (label, entry) <- entries domain]
        , "tick_callback" J..= row "line32_callback" (fst (lineCallback domain))
        , "irq_preemption" J..= peak domain ]
      | (domain, sites) <- zip domains ownedSites ] ])
  where
    entryOf label domain = head [(l, e) | (l, e) <- entries domain, l == label]

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

describe :: String -> Word32 -> Either SS.StackRefusal SS.StackReport -> J.Value
describe name entry (Left refusal) = J.object ["name" J..= name, "entry" J..= hex entry, "refusal" J..= show refusal]
describe name entry (Right report) = let SS.StackDepth bytes = SS.reportDepth report in J.object
  ["name" J..= name, "entry" J..= hex entry, "bytes" J..= bytes, "chain" J..= map hex (SS.reportChain report),
   "conditions" J..= map show (foldr (:) [] (SS.reportConditions report))]
