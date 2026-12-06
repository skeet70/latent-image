{-# LANGUAGE OverloadedStrings #-}
-- | Schema of task43-retained-provenance.jsonl: one summary, the stock dispatch sites task 43 reaches, and one
-- record per retained target witness.
--
-- A `stock register call` or `stock same-cell dispatch` target is reached through the `blx` at a stock dispatch
-- site, so its site must be a `stock_dispatch` record's pc and its chain and origin must equal that record's.
-- A `platform_slot` target must be the address and stack depth the platform stack file gives its symbol.
module Replacement.Saclac.Task43Provenance
  ( Address (..)
  , Domain (..)
  , TargetKind (..)
  , Witness (..)
  , PlatformSlot (..)
  , Provenance (..)
  , PlatformStack
  , parsePlatformStack
  , checkProvenance
  ) where

import Control.Monad (forM_, unless, when)
import qualified Data.Aeson as J
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson ((.:))
import qualified Data.Aeson.Types as J
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import qualified Data.Text as T
import Data.Word (Word32)
import Numeric (readHex, showHex)

newtype Address = Address Word32 deriving (Eq, Ord)

instance Show Address where
  show (Address a) = "0x" ++ showHex a ""

instance J.FromJSON Address where
  parseJSON = J.withText "address" $ \text -> case T.unpack text of
    '0' : 'x' : digits@(_ : _) | all (`elem` ("0123456789abcdef" :: String)) digits
                               , [(value, "")] <- readHex digits, value <= toInteger (maxBound :: Word32) ->
      pure (Address (fromInteger value))
    _ -> fail ("not a lowercase 0x address: " ++ show text)

data Domain = DomainA | DomainB deriving (Eq, Ord, Show)

data TargetKind
  = StockDirectCall
  | StockDirectBranch
  | StockRegisterCall
  | StockSameCellDispatch Address
  deriving (Eq, Ord, Show)

data Witness = Witness {witnessTarget :: Address, witnessSite :: Address, witnessKind :: TargetKind}
  deriving (Eq, Ord, Show)

data PlatformSlot = PlatformSlot
  { slotTarget :: Address
  , slotDomain :: Domain
  , slotOffset :: Address
  , slotSymbol :: String
  , slotStackBytes :: Int
  }
  deriving (Eq, Show)

data Provenance = Provenance
  { provenanceDispatches :: S.Set Address
  , provenanceWitnesses :: [Witness]
  , provenanceSlots :: [PlatformSlot]
  }

-- | Each domain's entries by symbol: address and stack bytes.
type PlatformStack = M.Map Domain (M.Map String (Address, Int))

parsePlatformStack :: J.Value -> J.Parser PlatformStack
parsePlatformStack = J.withObject "platform stack" $ \o -> do
  a <- o .: "a" >>= entries
  b <- o .: "b" >>= entries
  pure (M.fromList [(DomainA, a), (DomainB, b)])
 where
  entries = J.withObject "platform domain" $ \o -> o .: "entries" >>= traverse entry
  entry = J.withObject "platform entry" $ \o -> (,) <$> (Address <$> o .: "address") <*> o .: "stack_bytes"

data Line
  = Summary
  | Dispatch Address J.Value J.Value
  | Target Witness J.Value J.Value
  | Slot PlatformSlot

checkProvenance :: PlatformStack -> [B.ByteString] -> Either String Provenance
checkProvenance platform rawLines = do
  parsed <- traverse line (zip [1 :: Int ..] (filter (not . B.null) rawLines))
  let summaries = length [() | Summary <- parsed]
      dispatches = M.fromListWith (++) [(pc, [(chain, origin)]) | Dispatch pc chain origin <- parsed]
      witnesses = [(w, chain, origin) | Target w chain origin <- parsed]
      slots = [s | Slot s <- parsed]
  unless (summaries == 1) (Left ("provenance has " ++ show summaries ++ " summary records, not 1"))
  forM_ (M.toList dispatches) $ \(pc, found) ->
    when (length found > 1) (Left ("two stock_dispatch records for " ++ show pc))
  forM_ witnesses $ \(w, chain, origin) -> case witnessKind w of
    StockRegisterCall -> dispatched dispatches w chain origin
    StockSameCellDispatch _ -> dispatched dispatches w chain origin
    _ -> Right ()
  let keys = map (\(w, _, _) -> w) witnesses
  unless (S.size (S.fromList keys) == length keys) (Left "two target records name the same target, site and kind")
  let slotKeys = [(slotDomain s, slotOffset s) | s <- slots]
  unless (S.size (S.fromList slotKeys) == length slotKeys) (Left "two platform_slot records name the same domain and slot")
  forM_ slots $ \s -> case M.lookup (slotSymbol s) (M.findWithDefault M.empty (slotDomain s) platform) of
    Nothing -> Left ("platform_slot " ++ show (slotTarget s) ++ ": " ++ slotSymbol s ++ " is not a platform stack entry")
    Just (address, bytes)
      | address /= slotTarget s -> Left ("platform_slot " ++ show (slotTarget s) ++ ": " ++ slotSymbol s ++ " is at " ++ show address)
      | bytes /= slotStackBytes s -> Left ("platform_slot " ++ show (slotTarget s) ++ ": " ++ slotSymbol s ++ " takes " ++ show bytes ++ " B")
      | otherwise -> Right ()
  pure (Provenance (M.keysSet dispatches) keys slots)
 where
  dispatched dispatches w chain origin = case M.lookup (witnessSite w) dispatches of
    Just [(chain', origin')]
      | chain' /= chain -> Left (described w ++ " has a chain other than its stock_dispatch record's")
      | origin' /= origin -> Left (described w ++ " has an origin other than its stock_dispatch record's")
      | otherwise -> Right ()
    _ -> Left (described w ++ " names a site with no stock_dispatch record")
  described w = "target " ++ show (witnessTarget w) ++ " at " ++ show (witnessSite w)
  line (number, bytes) = either (\e -> Left ("provenance line " ++ show number ++ ": " ++ e)) Right
    (J.eitherDecodeStrict' bytes >>= J.parseEither record)

record :: J.Value -> J.Parser Line
record = J.withObject "provenance record" $ \o -> do
  name <- o .: "record"
  case name :: String of
    "summary" -> do
      exact o ["record", "task43_entry", "machines", "walked_instructions", "direct_call_instructions", "bank_elf_sha256", "inputs_sha256"]
      pure Summary
    "stock_dispatch" -> do
      exact o ["record", "dispatch_pc", "word", "chain", "origin"]
      _ <- o .: "word" :: J.Parser Address
      Dispatch <$> o .: "dispatch_pc" <*> chainOf o <*> o .: "origin"
    "target" -> do
      kindName <- o .: "kind"
      kind <- case kindName :: String of
        "stock direct call" -> StockDirectCall <$ exact o targetKeys
        "stock direct branch" -> StockDirectBranch <$ exact o targetKeys
        "stock register call" -> StockRegisterCall <$ exact o targetKeys
        "stock same-cell dispatch" -> do
          exact o ("cell" : targetKeys)
          StockSameCellDispatch <$> o .: "cell"
        other -> fail ("unknown target kind " ++ show other)
      witness <- Witness <$> o .: "target" <*> o .: "site" <*> pure kind
      Target witness <$> chainOf o <*> o .: "origin"
    "platform_slot" -> do
      exact o ["record", "target", "domain", "root", "slot", "source", "operation", "symbol", "stack_bytes"]
      domainName <- o .: "domain"
      domain <- case domainName :: String of
        "A" -> pure DomainA
        "B" -> pure DomainB
        other -> fail ("unknown platform domain " ++ show other)
      _ <- o .: "root" :: J.Parser Address
      _ <- o .: "source" :: J.Parser Address
      Address offset <- o .: "slot"
      when (offset `mod` 4 /= 0) (fail ("platform slot " ++ show (Address offset) ++ " is not a word offset"))
      operation <- o .: "operation"
      when (null (operation :: String)) (fail "platform_slot operation is empty")
      bytes <- o .: "stack_bytes"
      when (bytes < 0) (fail "platform_slot stack_bytes is negative")
      target <- o .: "target"
      symbol <- o .: "symbol"
      pure (Slot (PlatformSlot target domain (Address offset) symbol bytes))
    other -> fail ("unknown record " ++ show other)
 where
  targetKeys = ["record", "target", "site", "kind", "chain", "origin"]
  chainOf o = do
    links <- o .: "chain" :: J.Parser [J.Value]
    mapM_ link links
    pure (J.toJSON links)
  link = J.withObject "chain link" $ \o -> do
    exact o ["site", "entry"]
    _ <- o .: "site" :: J.Parser Address
    _ <- o .: "entry" :: J.Parser Address
    pure ()

exact :: J.Object -> [String] -> J.Parser ()
exact o keys = do
  let present = S.fromList (map K.toString (KM.keys o))
      expected = S.fromList keys
  unless (present == expected) $
    fail ("keys " ++ show (S.toList present) ++ ", expected " ++ show (S.toList expected))
