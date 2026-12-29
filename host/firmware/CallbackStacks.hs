{-# LANGUAGE OverloadedStrings #-}
-- | Owned callbacks against the stacks and cores of the tasks and interrupts that run them.
module CallbackStacks
  ( CallbackStacks
  , parseCallbackStacks
  , CallbackDepth (..)
  , callbackDepths
  , fits
  ) where

import qualified ArmElf as ELF
import Control.Monad (unless)
import Data.Aeson (Value, withObject, (.:), (.:?))
import Data.Aeson.Types (Parser)
import Data.List (isPrefixOf, isSuffixOf, (\\))
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified EngineStack as E

newtype StackName = StackName String deriving (Eq, Ord)

-- | A mangled name is declared by its path, which ends it.
data CallbackName = Exported String | MangledPath String deriving (Eq, Ord)

-- | Core 1's interrupt exits do not restore Thumb IT state.
data Core = Core0 | Core1 deriving (Eq)

-- | The bytes an owned callback may use on each stack and its core, the callbacks and the prefix every exported
-- callback carries.
data CallbackStacks = CallbackStacks (M.Map StackName (Word32, Core)) [(CallbackName, [StackName])] String

data CallbackDepth = CallbackDepth
  { callbackSymbol :: String
  , callbackStack :: String
  , callbackOwned :: Word32
  , callbackAllowed :: Word32
  }
  deriving (Eq, Show)

fits :: CallbackDepth -> Bool
fits depth = callbackOwned depth <= callbackAllowed depth

parseCallbackStacks :: Value -> Parser CallbackStacks
parseCallbackStacks = withObject "callback stacks" $ \o -> do
  schema <- o .: "schema"
  unless (schema == (1 :: Int)) (fail "unsupported callback stack schema")
  prefix <- o .: "exported_prefix"
  unless (not (null prefix)) (fail "empty callback prefix")
  stacks <- mapM stack =<< o .: "stacks"
  callbacks <- mapM callback =<< o .: "callbacks"
  let known = M.fromList stacks
  unless (M.size known == length stacks) (fail "duplicate stack")
  unless (S.size (S.fromList (map fst callbacks)) == length callbacks) (fail "duplicate callback")
  unless (all (\(_, on) -> not (null on) && all (`M.member` known) on) callbacks) (fail "callback on no declared stack")
  pure (CallbackStacks known callbacks prefix)
 where
  stack = withObject "stack" $ \o -> do
    bytes <- o .: "bytes"
    reserve <- o .: "reserve"
    evidence <- o .: "evidence" :: Parser String
    unless (reserve < bytes && not (null (words evidence))) (fail "stack needs evidence and a reserve below its size")
    name <- o .: "name"
    core <- o .: "core" >>= \number -> case number :: Int of
      0 -> pure Core0
      1 -> pure Core1
      _ -> fail "unknown core"
    pure (StackName name, (bytes - reserve, core))
  callback = withObject "callback" $ \o -> do
    symbol <- o .:? "symbol"
    path <- o .:? "path"
    name <- case (symbol, path) of
      (Just text, Nothing) -> pure (Exported text)
      (Nothing, Just text) | not (null text) -> pure (MangledPath text)
      _ -> fail "callback needs exactly one symbol or path"
    on <- o .: "stacks"
    pure (name, map StackName on)

-- | Each declared callback's direct owned depth on each of its stacks. An exported callback the declaration does not
-- name refuses, as does a declared one that names no single function of the link, and one on core 1 that reaches a Thumb
-- function or branches through a register.
callbackDepths :: ELF.Elf -> (Word32 -> Bool) -> CallbackStacks -> Either String [CallbackDepth]
callbackDepths elf inside (CallbackStacks stacks callbacks prefix) = do
  let functions = [ELF.symbolName s | s <- ELF.elfSymbols elf, ELF.symbolKind s == ELF.FunctionSymbol, ELF.symbolSize s > 0, inside (ELF.symbolValue s)]
      undeclared = filter (prefix `isPrefixOf`) functions \\ [name | (Exported name, _) <- callbacks]
      resolve name = case filter (matches name) functions of
        [function] -> Right function
        found -> Left ("callback " ++ shown name ++ " names " ++ show (length found) ++ " functions in the link")
  unless (null undeclared) (Left ("callbacks with no declared stack: " ++ unwords undeclared))
  concat <$> mapM (\(name, on) -> do
    function <- resolve name
    depth <- either (Left . ((function ++ ": ") ++) . show) Right (E.stackDepth elf inside function)
    let runners = [(label, allowed, core) | StackName label <- on, Just (allowed, core) <- [M.lookup (StackName label) stacks]]
    unless (null [() | (_, _, Core1) <- runners]) (armOnly function)
    pure [CallbackDepth function label depth allowed | (label, allowed, _) <- runners]) callbacks
 where
  armOnly function = do
    reached <- either (Left . ((function ++ ": ") ++) . show) Right (E.stackEdges elf inside Nothing function)
    unless (null (E.inventoryThumb reached)) (Left (function ++ " runs on core 1 and reaches Thumb code: " ++ unwords (E.inventoryThumb reached)))
    unless (null (E.inventoryRegisters reached)) (Left (function ++ " runs on core 1 and branches through a register"))
  matches (Exported name) = (== name)
  matches (MangledPath path) = (path `isSuffixOf`)
  shown (Exported name) = name
  shown (MangledPath path) = path
