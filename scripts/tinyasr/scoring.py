import re


def tokens(text):
    text = text.lower().replace('+', ' plus ').replace('’', "'")
    for digit, word in [('10', 'ten'), ('6', 'six'), ('8', 'eight'), ('5', 'five')]:
        text = text.replace(digit, word)
    return re.findall("[a-z0-9']+", text)
