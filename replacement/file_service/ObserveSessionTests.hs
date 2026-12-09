{-# LANGUAGE OverloadedStrings #-}

-- | file-service-observe's session: what each launch boots, the reset observation's spec and a step's watch.
module Main (main) where

import Control.Monad (forM_, unless)
import Data.Aeson (Value (..), decode)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (parseJSON, parseMaybe)
import qualified Data.ByteString.Lazy.Char8 as BLC
import Data.Either (isLeft)
import Data.Word (Word32)
import Emulation.BridgeBoot (BootNand (..), BridgeBoot (..))
import Emulation.PresentationSites (PresentationInstruction (..), PresentationSites (..))
import FujiModPaths (fujimodRamPushBridge)
import Replacement.FileService.ObserveSession
import System.Exit (exitFailure)

boot :: Maybe FilePath -> BridgeBoot
boot card = BridgeBoot
  { bootRunDocument = "/sdk/xm1-150.json", bootRom = "/inputs/bootrom.bin", bootDat = "/stage/candidate.DAT"
  , bootNand = AdjustmentNand "/inputs/f7-1.nand", bootOutput = "/work/owned", bootCheckpoints = "/work/owned/unused-checkpoints"
  , bootFresh = False, bootCard = card, bootPresentation = Nothing, bootSdRamImage = Nothing }

sites :: PresentationSites
sites = PresentationSites 0xea4cd0c6
  (PresentationInstruction 0x04010a40 0xe1a04000) (PresentationInstruction 0x04010b04 0xe1a00004)
  (PresentationInstruction 0x04010c10 0xe8bd8010) (PresentationInstruction 0x04010c40 0xe5c32160)

sitesJson :: Maybe Value
sitesJson = decode
  "{\"published_enter\":\"0xea4cd0c6\",\"after_wait\":{\"pc\":\"0x04010a40\",\"word\":\"0xe1a04000\"},\
  \\"finish\":{\"pc\":\"0x04010b04\",\"word\":\"0xe1a00004\"},\"hand_off_return\":{\"pc\":\"0x04010c10\",\"word\":\"0xe8bd8010\"},\
  \\"front_store\":{\"pc\":\"0x04010c40\",\"word\":\"0xe5c32160\"}}"

-- | The value after FLAG when FLAG appears once.
option :: String -> [String] -> Maybe String
option flag arguments = case [value | (name, value) <- zip arguments (drop 1 arguments), name == flag] of
  [value] -> Just value
  _ -> Nothing

member :: String -> Value -> Maybe Value
member name (Object fields) = KM.lookup (K.fromString name) fields
member _ _ = Nothing

rangesOf :: String -> Value -> Maybe [(Word32, Word32)]
rangesOf name value = member name value >>= parseMaybe parseJSON >>= mapM pair
  where
    pair [low, high] = Just (low, high)
    pair _ = Nothing

within :: (Word32, Word32) -> (Word32, Word32) -> Bool
within (low, high) (low', high') = low' <= low && high <= high'

-- | Sorted and disjoint, each range inside one of them and each of them bounded by input ends.
covers :: [(Word32, Word32)] -> [(Word32, Word32)] -> Bool
covers inputs merged =
  and (zipWith (\(_, high) (low, _) -> high < low) merged (drop 1 merged))
    && all (\range -> any (within range) merged) inputs
    && all (\(low, high) -> low `elem` map fst inputs && high `elem` map snd inputs) merged

bounds :: GuestRange -> (Word32, Word32)
bounds (GuestRange low high) = (low, high)

main :: IO ()
main = do
  let spec = "/work/owned/spec.json"
      card = Just "/inputs/card.img"
      (composedBridge, composed) = sessionCommand (ComposedSession sites) (boot card) spec
      (_, cardless) = sessionCommand (ComposedSession sites) (boot Nothing) spec
      (namedBridge, named) = sessionCommand (NamedBridge "/requal/bridge.sh") (boot card) spec
      writes = [GuestRange 0x910134 0x910140, GuestRange 0x910218 0x9102e0, GuestRange 0x910140 0x910208]
      fetches = [GuestRange 0x7115a4 0x7118fc, GuestRange 0xbf0000 0xbf2000, GuestRange 0xbf0100 0xbf0200, GuestRange 0xbf1800 0xbf2400]
      field = GuestRange 35011056 35011060
      traced = watchBegin 1048576 writes fetches [field]
      untraced = watchBegin 1048576 writes fetches []
      state = String "state"
      capture = String "capture"
      reset = observationSpec
        [ ObservedSite 0x71bc2c "fs:result_acquire" (Just (state, capture)), ObservedSite 0x7120d8 "worker:0x2" (Just (state, capture))
        , ObservedSite 0x7120d8 "attach-body" Nothing, ObservedSite 0x4071221c "fresh-body-alias" Nothing ]
        4000000 writes fetches [field] 1048576
      checks =
        [ ("the composed session runs xm1-viewer's FujiMod bridge", composedBridge == fujimodRamPushBridge)
        , ("the composed session fresh-boots the DAT", "--fresh-boot" `elem` composed && option "--installed-dat" composed == Just "/stage/candidate.DAT")
        , ("the composed session carries the image's presentation sites", (option "--presentation-sites" composed >>= decode . BLC.pack) == sitesJson && sitesJson /= Nothing)
        , ("the composed session runs the reset observation", option "--reset-observation" composed == Just spec)
        , ("the composed session boots the card", option "--sd-card-image" composed == card)
        , ("a cardless composed session names no card", "--sd-card-image" `notElem` cardless)
        , ("a named bridge is the launcher", namedBridge == "/requal/bridge.sh")
        , ("a named bridge fresh-boots the DAT alone", "--fresh-boot" `elem` named && "--presentation-sites" `notElem` named)
        , ("both launches boot the same inputs", all (\flag -> option flag named == option flag composed && option flag named /= Nothing)
            ["--run", "--boot-rom", "--installed-dat", "--adjustment-nand", "--output", "--ram-push-checkpoints", "--sd-card-image", "--reset-observation"])
        , ("a step's watch covers its writes, fetches and read range", maybe False (covers (map bounds (writes ++ fetches ++ [field]))) (rangesOf "ranges" traced))
        , ("a step's watch reads the read range", rangesOf "read_ranges" traced == Just [bounds field])
        , ("a step's watch writes the read range", maybe False (bounds field `elem`) (rangesOf "write_ranges" traced))
        , ("a step's watch without a read range reads nothing", member "read_ranges" untraced == Nothing && rangesOf "write_ranges" untraced == Just (map bounds writes))
        , ("an untraced watch covers its writes and fetches", maybe False (covers (map bounds (writes ++ fetches))) (rangesOf "ranges" untraced))
        , ("a traced site's label replaces the observer's at its address", (member "sites" reset >>= member "0x7120d8") == Just (String "attach-body"))
        , ("a replaced site keeps the observer's reads", (member "reads" reset >>= member "0x7120d8") == Just state)
        , ("a traced site at a new address is a site", (member "sites" reset >>= member "0x4071221c") == Just (String "fresh-body-alias"))
        , ("the reset observation reads and writes the read range", rangesOf "read_ranges" reset == Just [bounds field] && maybe False (bounds field `elem`) (rangesOf "write_ranges" reset))
        , ("a read range parses", parseGuestRange "[35011056,35011060]" == Right field)
        , ("an empty read range is refused", isLeft (parseGuestRange "[35011060,35011060]"))
        , ("a read range needs both ends", isLeft (parseGuestRange "[35011056]"))
        , ("a read range is 32-bit", isLeft (parseGuestRange "[4294967295,4294967296]"))
        ]
      failures = [name | (name, False) <- checks]
  forM_ failures (putStrLn . ("failed: " ++))
  unless (null failures) exitFailure
