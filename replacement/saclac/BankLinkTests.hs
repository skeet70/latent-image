{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Data.Aeson (Value (..), eitherDecodeFileStrict')
import qualified Data.Aeson.KeyMap as KeyMap
import Data.Foldable (toList)
import Data.List (isInfixOf, isSuffixOf, nub)
import qualified Data.Set as Set
import qualified Data.Text as Text
import System.Environment (getArgs)
import System.Exit (exitFailure)

data Domain = DomainA | DomainB deriving (Eq, Show)

newtype Symbol = Symbol String deriving (Eq, Ord, Show)

main :: IO ()
main = do
  arguments <- getArgs
  case arguments of
    symbolsPath : disasmPath : registers -> do
      linked <- linkedSymbols <$> readFile symbolsPath
      required <- concat <$> traverse bankExports registers
      calls <- crossDomainReferences <$> readFile disasmPath
      let missing = filter (`Set.notMember` linked) required
      report "register export absent from the linked bank" [name | Symbol name <- missing]
      report "reference between domain A and domain B bodies" [caller <> " -> " <> callee | (Symbol caller, Symbol callee) <- calls]
      if null required
        then fail "no register row names a bank export"
        else if null missing && null calls then putStrLn "bank-link-tests: passed" else exitFailure
    _ -> fail "usage: bank-link-tests SYMBOLS DISASM SHIMS_JSON..."

report :: String -> [String] -> IO ()
report label = mapM_ (\item -> putStrLn (label <> ": " <> item))

linkedSymbols :: String -> Set.Set Symbol
linkedSymbols text = Set.fromList [Symbol (last fields) | fields <- words <$> lines text, length fields >= 3]

-- Every symbol a register row's `export` evidence names for the fixed bank.
bankExports :: FilePath -> IO [Symbol]
bankExports path = do
  decoded <- eitherDecodeFileStrict' path
  register <- either (fail . ((path <> ": ") <>)) pure decoded
  pure
    [ Symbol (Text.unpack symbol)
    | row <- array "rows" register
    , evidence <- array "evidence" row
    , text "image" evidence == Just "//replacement/saclac:saclac-image"
    , text "kind" evidence == Just "export"
    , String symbol <- array "symbols" evidence
    ]
  where
    field key (Object object) = KeyMap.lookup key object
    field _ _ = Nothing
    array key value = case field key value of
      Just (Array items) -> toList items
      _ -> []
    text key value = case field key value of
      Just (String item) -> Just item
      _ -> Nothing

-- (function, referenced symbol) pairs whose two symbols belong to different domains.
crossDomainReferences :: String -> [(Symbol, Symbol)]
crossDomainReferences = nub . go Nothing . lines
  where
    go _ [] = []
    go current (line : rest) = case functionHeader line of
      Just name -> go (Just name) rest
      Nothing ->
        [ (caller, callee)
        | Just caller <- [current]
        , callee <- toList (reference line)
        , Just callerDomain <- [domainOf caller]
        , Just calleeDomain <- [domainOf callee]
        , callerDomain /= calleeDomain
        ]
          <> go current rest

-- `00b83ac0 <name>:`
functionHeader :: String -> Maybe Symbol
functionHeader line = case words line of
  [address, label]
    | length address == 8, ">:" `isSuffixOf` label -> Just (Symbol (drop 1 (take (length label - 2) label)))
  _ -> Nothing

-- The `<name>` or `<name+0x..>` operand of an instruction line.
reference :: String -> Maybe Symbol
reference line = case break (== '<') line of
  (_, '<' : target) -> Just (Symbol (takeWhile (\character -> character /= '+' && character /= '>') target))
  _ -> Nothing

domainOf :: Symbol -> Maybe Domain
domainOf (Symbol name) = case ("xm1_rtos_objects_bank_a" `isInfixOf` name, "xm1_rtos_objects_bank_b" `isInfixOf` name) of
  (True, False) -> Just DomainA
  (False, True) -> Just DomainB
  _ -> Nothing
